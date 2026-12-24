import { useState } from "react";

import Modal from "./Modal";

import viewStyles from "../views/ServerView.module.css";
import styles from "../views/Settings.module.css";

/**
 * The way to start an old Minecraft with Log4Shell left open.
 *
 * Folded away and behind a question on purpose: the protection is on without
 * anybody choosing it, and turning it off hands this computer to whoever can
 * chat there. Drawn only for a version that has the hole.
 */
export default function Log4ShellSetting({
  what,
  allowed,
  onChange,
}: {
  what: "server" | "game";
  allowed: boolean;
  onChange: (allowed: boolean) => void;
}) {
  const [asking, setAsking] = useState(false);
  return (
    <details className={styles.details} style={{ marginTop: 12 }}>
      <summary>Log4Shell protection{allowed && " (off)"}</summary>
      <label className={viewStyles.settingToggle} style={{ marginTop: 4 }}>
        <input
          type="checkbox"
          checked={!allowed}
          onChange={(e) => (e.target.checked ? onChange(false) : setAsking(true))}
        />
        <span>
          <strong>Protect this {what} against Log4Shell</strong>
          <span className={viewStyles.settingWhy}>
            This version of Minecraft has a hole that lets a chat message run
            programs on the computer that receives it. Geode closes it every
            time the {what} starts. Leave this on.
          </span>
        </span>
      </label>
      {asking && (
        <Modal
          title="Turn off Log4Shell protection?"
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
            {what === "server"
              ? "Anybody who can join this server could then take over this computer by typing one line in chat."
              : "Anybody who can chat on a server you play on could then take over this computer by typing one line."}{" "}
            Only do this if something will not start with the protection on, and
            you trust everybody who can reach it.
          </p>
        </Modal>
      )}
    </details>
  );
}
