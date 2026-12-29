import { useEffect, useState } from "react";
import { MonitorX, WifiOff } from "lucide-react";

import { computers } from "./api";
import type { Computer } from "./types";
import styles from "./manage.module.css";

/**
 * In place of what could not be read from another computer: why, and what can
 * be done about it.
 *
 * A computer that took this device off its list is asked about separately,
 * because trying again does nothing for that.
 */
export function Trouble({
  computerId,
  why,
  onRetry,
}: {
  computerId: string;
  why: string;
  onRetry: () => void;
}) {
  const [computer, setComputer] = useState<Computer | null>(null);
  const [trying, setTrying] = useState(false);

  useEffect(() => {
    let over = false;
    computers.list().then(
      (all) => !over && setComputer(all.find((c) => c.id === computerId) ?? null),
      () => {},
    );
    return () => {
      over = true;
    };
  }, [computerId, why]);

  if (computer?.removed) {
    return (
      <div className={styles.trouble}>
        <MonitorX size={22} />
        <p className={styles.troubleTitle}>This device was removed on {computer.name}</p>
        <p>To look after its servers again, pair with it again.</p>
      </div>
    );
  }
  return (
    <div className={styles.trouble}>
      <WifiOff size={22} />
      <p className="selectable">{why}</p>
      <button
        className="btn"
        disabled={trying}
        onClick={() => {
          // Long enough to be seen when the answer is the same one at once.
          setTrying(true);
          setTimeout(() => setTrying(false), 1500);
          onRetry();
        }}
      >
        Try again
      </button>
    </div>
  );
}
