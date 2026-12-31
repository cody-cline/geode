import { useState } from "react";
import clsx from "clsx";
import { Loader2 } from "lucide-react";

import Modal from "../components/Modal";
import styles from "./manage.module.css";

/** Something to be sure about before it is done to a server. */
export interface Question {
  title: string;
  body: string;
  verb: string;
  danger?: boolean;
  /** Whether there is a place to say why, for those it is done to. */
  reason?: boolean;
  /** Somebody has to press this one: Enter is not agreeing to anything. */
  agreeing?: boolean;
  /** Reports its own failure. The question goes away either way. */
  go: (reason?: string) => Promise<void>;
}

export function Ask({ question, onClose }: { question: Question; onClose: () => void }) {
  const [busy, setBusy] = useState(false);
  const [reason, setReason] = useState("");

  async function go() {
    setBusy(true);
    await question.go(reason.trim() || undefined);
    onClose();
  }

  return (
    <Modal
      title={question.title}
      onClose={onClose}
      width={460}
      footer={
        <>
          <button className="btn" onClick={onClose}>
            Cancel
          </button>
          <button
            className={clsx("btn", question.danger ? "btn-danger" : "btn-primary")}
            disabled={busy}
            data-enter={question.agreeing ? "never" : undefined}
            onClick={() => void go()}
          >
            {busy && <Loader2 size={14} className="spin" />}
            {question.verb}
          </button>
        </>
      }
    >
      <p className={styles.askBody}>{question.body}</p>
      {question.reason && (
        <input
          className="input"
          placeholder="Reason (optional)"
          aria-label="Reason"
          value={reason}
          onChange={(e) => setReason(e.target.value)}
        />
      )}
    </Modal>
  );
}
