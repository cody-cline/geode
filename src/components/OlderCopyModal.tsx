import { Play } from "lucide-react";

import Modal from "./Modal";
import { launchInstance } from "../lib/actions";
import { useStore } from "../lib/store";
import type { OlderCopyRequest } from "../lib/store";
import { playedElsewhere, syncSentence } from "../lib/sync";

import styles from "./OfflinePlayModal.module.css";

/**
 * The question before a copy is played that is older than the one on another
 * computer. It follows what that computer does while it is up, so waiting here
 * is enough: when the changes arrive it says so, and Play is only Play.
 */
export default function OlderCopyModal({
  request,
  onClose,
}: {
  request: OlderCopyRequest;
  onClose: () => void;
}) {
  const { instance, offline } = request;
  const sync = useStore((s) => s.sync.instances[instance.id]) ?? request.sync;
  const elsewhere = playedElsewhere(sync);
  // A try that failed brought nothing, so what is here is still the older copy.
  const older = sync.state === "behind" || sync.state === "failed";
  const onTheWay = older || sync.state === "copying" || elsewhere !== undefined;

  function play() {
    onClose();
    void launchInstance(instance, offline, older);
  }

  return (
    <Modal
      title={
        sync.state === "failed"
          ? `Could not get the newest copy from ${sync.with}`
          : onTheWay
            ? `${sync.with} has newer changes`
            : `The changes from ${sync.with} are here`
      }
      subtitle={instance.name}
      onClose={onClose}
      width={460}
      footer={
        // Enter presses the filled one, so while it is a choice that is Wait.
        older ? (
          <>
            <button className="btn" onClick={play}>
              Play the older copy
            </button>
            <button className="btn btn-primary" onClick={onClose}>
              Wait
            </button>
          </>
        ) : (
          <>
            <button className="btn" onClick={onClose}>
              Close
            </button>
            <button
              className="btn btn-primary"
              onClick={play}
              disabled={elsewhere !== undefined}
              title={elsewhere}
            >
              <Play size={14} fill="currentColor" />
              Play
            </button>
          </>
        )
      }
    >
      <p style={{ fontSize: 13, color: "var(--text-dim)", lineHeight: 1.6 }}>
        {onTheWay ? syncSentence(sync) : "Both computers have the same copy again."}
      </p>
      {older && (
        <p className={styles.caveat}>
          If you play now, you start from the older copy on this computer. If both computers
          change the same world, both worlds are kept.
        </p>
      )}
    </Modal>
  );
}
