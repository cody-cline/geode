import { useEffect, useRef, useState } from "react";
import { AlertTriangle, ArrowLeft, Loader2, ScanLine } from "lucide-react";

import { errorMessage } from "../lib/api";
import { computers } from "./api";
import type { Computer } from "./types";
import styles from "./manage.module.css";

/** Pairing with a computer: its link, however it got here, and the password. */
export function AddComputerForm({
  onAdded,
  link: opened = "",
  suggestedName = "",
  children,
}: {
  onAdded: (computer: Computer) => void;
  /** One that was opened or scanned. Another one can come while this is up. */
  link?: string;
  /** For the other computer to call this device. */
  suggestedName?: string;
  /** Another way to come by the link, above the box for it. */
  children?: React.ReactNode;
}) {
  const [link, setLink] = useState(opened);
  const [password, setPassword] = useState("");
  const [typedName, setName] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const passwordBox = useRef<HTMLInputElement>(null);
  const problemLine = useRef<HTMLParagraphElement>(null);
  const name = typedName ?? suggestedName;

  // On a phone it is under the keyboard until it is brought up from there.
  useEffect(() => {
    if (problem) problemLine.current?.scrollIntoView({ block: "nearest" });
  }, [problem]);

  useEffect(() => {
    if (!opened) return;
    setLink(opened);
    setProblem(null);
    passwordBox.current?.focus();
  }, [opened]);

  async function pair(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    setProblem(null);
    try {
      onAdded(await computers.add(link.trim(), password, name.trim()));
    } catch (e) {
      setProblem(errorMessage(e));
      setBusy(false);
    }
  }

  return (
    <form className={styles.form} onSubmit={(e) => void pair(e)}>
      <p className={styles.askBody}>
        On that computer, open Devices in Geode's Settings and press Pair a
        device. {children ? "Scan the picture it shows, or paste its link." : "Paste its link here."}
      </p>
      {children}
      <label>
        <span className="label">Link</span>
        <input
          className="input"
          placeholder="geode://manage?…"
          value={link}
          // Not on a phone, where it would bring up the keyboard over the camera's button.
          autoFocus={!link && !children}
          onChange={(e) => setLink(e.target.value)}
          autoCapitalize="none"
          autoCorrect="off"
          autoComplete="off"
          spellCheck={false}
        />
      </label>
      <label>
        <span className="label">Password</span>
        <input
          ref={passwordBox}
          className="input"
          type="password"
          value={password}
          onChange={(e) => setPassword(e.target.value)}
          autoComplete="off"
        />
        <span className="hint">
          The one chosen in Geode on that computer. You are asked for it once.
        </span>
      </label>
      <label>
        <span className="label">Name for this device</span>
        <input
          className="input"
          value={name}
          onChange={(e) => setName(e.target.value)}
          autoComplete="off"
        />
        <span className="hint">What that computer calls it in its list.</span>
      </label>
      {problem && (
        <p className={styles.problem} role="alert" ref={problemLine}>
          <AlertTriangle size={14} />
          {problem}
        </p>
      )}
      <button
        className="btn btn-primary"
        disabled={busy || !link.trim() || !password || !name.trim()}
      >
        {busy && <Loader2 size={15} className="spin" />}
        Pair
      </button>
    </form>
  );
}

/**
 * The same as a screen of its own, for a phone.
 *
 * `scan` draws the camera. It is given what to do with the link it finds, and
 * how to go away without one.
 */
export function AddComputer({
  onAdded,
  onCancel,
  link: opened,
  suggestedName,
  scan,
}: {
  onAdded: (computer: Computer) => void;
  onCancel: () => void;
  link?: string;
  suggestedName?: string;
  scan: (found: (link: string) => void, close: () => void) => React.ReactNode;
}) {
  const [link, setLink] = useState(opened);
  const [scanning, setScanning] = useState(false);

  useEffect(() => {
    setLink(opened);
    setScanning(false);
  }, [opened]);

  return (
    <>
      {scanning &&
        scan(
          (found) => {
            setLink(found);
            setScanning(false);
          },
          () => setScanning(false),
        )}
      {/* Out of sight and not gone, so what was typed is there afterwards. */}
      <div className={styles.page} hidden={scanning}>
        <header className={styles.top}>
          <button className="btn btn-ghost btn-icon" onClick={onCancel} aria-label="Back">
            <ArrowLeft size={18} />
          </button>
          <h1>Add a computer</h1>
        </header>
        <AddComputerForm onAdded={onAdded} link={link} suggestedName={suggestedName}>
          <button type="button" className="btn" onClick={() => setScanning(true)}>
            <ScanLine size={16} />
            Scan the picture
          </button>
        </AddComputerForm>
      </div>
    </>
  );
}
