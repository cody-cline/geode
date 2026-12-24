import type { ReactNode } from "react";

import StatusNote from "./StatusNote";

import viewStyles from "../views/ServerView.module.css";
import styles from "../views/Settings.module.css";

/**
 * The way to run something with no sandbox around it, folded away like
 * `Log4ShellSetting`. The question is not here: Geode asks it in a dialog of
 * the system's own when this is saved, because a page that could be taken over
 * must not be what answers it. See `ask` in `desktop.rs`.
 *
 * On a computer that cannot make one there is nothing to turn off, so it says
 * that instead, and what to do about it.
 */
export default function SandboxSetting({
  what,
  missing,
  allowed,
  onChange,
  limitsNetwork,
  isNew,
  children,
}: {
  what: "server" | "game";
  /** Why this computer cannot make a sandbox, or null when it can. */
  missing: string | null;
  allowed: boolean;
  onChange: (allowed: boolean) => void;
  /** Whether `children` says what the network is limited to. */
  limitsNetwork?: boolean;
  /** Whether it is off until somebody turns it on. */
  isNew?: boolean;
  /** Anything more to say about this one. */
  children?: ReactNode;
}) {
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
          onChange={(e) => onChange(!e.target.checked)}
        />
        <span>
          <strong>Keep this {what} in a sandbox</strong>
          <span className={viewStyles.settingWhy}>
            It can use its own folder and nothing else of yours, so a bad mod or
            somebody who breaks in cannot reach your files.{" "}
            {!limitsNetwork && "The network is not limited. "}
            {isNew
              ? "This is new on your system, and off until you turn it on."
              : "Leave this on."}{" "}
            Takes effect next start.
          </span>
        </span>
      </label>
      {children}
    </details>
  );
}
