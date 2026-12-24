import { useState, type ReactNode } from "react";

import Modal from "./Modal";
import StatusNote from "./StatusNote";

import viewStyles from "../views/ServerView.module.css";
import styles from "../views/Settings.module.css";

/**
 * The way to run something with no sandbox around it, folded away and behind a
 * question like the one in `Log4ShellSetting`.
 *
 * On a computer that cannot make one there is nothing to turn off, so it says
 * that instead, and what to do about it.
 */
export default function SandboxSetting({
  what,
  missing,
  allowed,
  onChange,
  children,
}: {
  what: "server" | "game";
  /** Why this computer cannot make a sandbox, or null when it can. */
  missing: string | null;
  allowed: boolean;
  onChange: (allowed: boolean) => void;
  /** Anything more to say about this one. */
  children?: ReactNode;
}) {
  const [asking, setAsking] = useState(false);
  if (missing && !allowed) {
    return (
      <div style={{ marginTop: 12 }}>
        <StatusNote
          line={{
            tone: "warn",
            title: `This ${what} runs without a sandbox`,
            detail: `Somebody who breaks into it can reach all your files. ${missing}`,
          }}
        />
      </div>
    );
  }
  return (
    <details className={styles.details} style={{ marginTop: 12 }}>
      <summary>Sandbox{allowed && " (off)"}</summary>
      <label className={viewStyles.settingToggle} style={{ marginTop: 4 }}>
        <input
          type="checkbox"
          checked={!allowed}
          onChange={(e) => (e.target.checked ? onChange(false) : setAsking(true))}
        />
        <span>
          <strong>Keep this {what} in a sandbox</strong>
          <span className={viewStyles.settingWhy}>
            It can use its own folder and nothing else of yours, so a bad mod or
            somebody who breaks in cannot reach your files. The network is not
            limited. Leave this on. Takes effect next start.
          </span>
        </span>
      </label>
      {children}
      {asking && (
        <Modal
          title="Turn off the sandbox?"
          onClose={() => setAsking(false)}
          width={460}
          footer={
            <>
              <button className="btn" onClick={() => setAsking(false)}>
                Keep it on
              </button>
              <button
                className="btn btn-danger"
                onClick={() => {
                  setAsking(false);
                  onChange(true);
                }}
              >
                Turn it off
              </button>
            </>
          }
        >
          <p className={viewStyles.eula}>
            A bad mod, or anybody who breaks into this {what}, could then read
            and change everything you can on this computer. Only do this if
            something will not work with the sandbox on, and you trust
            everything this {what} runs.
          </p>
        </Modal>
      )}
    </details>
  );
}
