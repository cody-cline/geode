import { memo, useLayoutEffect, useRef, useState } from "react";
import clsx from "clsx";
import { ArrowDown, SendHorizontal } from "lucide-react";

import { errorMessage } from "../lib/api";
import { parseLine, pieces } from "../lib/serverConsole";
import type { Row } from "./useServer";
import styles from "./manage.module.css";

/**
 * A line, for a narrow screen: the time, the level when it is one to notice,
 * and what was said. Which thread said it is on the computer's own console.
 */
const Line = memo(function Line({ row }: { row: Row }) {
  const { time, level, message } = parseLine(row.entry);
  const loud = level === "warn" || level === "error";
  return (
    <div className={clsx(styles.line, loud && styles[level])}>
      {time && <span className={styles.time}>{time} </span>}
      {loud && <span className={styles.level}>{level.toUpperCase()} </span>}
      {pieces(message).map((piece, i) => (
        <span key={i} className={piece.kind && styles[piece.kind]}>
          {piece.text}
        </span>
      ))}
    </div>
  );
});

export function ConsoleTab({
  rows,
  running,
  reading,
  send,
}: {
  /** Null until the older ones have been read. */
  rows: Row[] | null;
  running: boolean;
  /** Told whether somebody is reading further up. */
  reading: React.RefObject<boolean>;
  send: (command: string) => Promise<unknown>;
}) {
  const scroller = useRef<HTMLDivElement>(null);
  const [below, setBelow] = useState(false);
  const [command, setCommand] = useState("");
  const [sending, setSending] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);

  const toEnd = () => {
    const el = scroller.current;
    if (el) el.scrollTop = el.scrollHeight;
  };

  // Follows the last line, unless somebody scrolled away from it.
  useLayoutEffect(() => {
    if (reading.current) setBelow(true);
    else toEnd();
  }, [rows, reading]);

  // The keyboard comes up from below and takes half of this away.
  useLayoutEffect(() => {
    const el = scroller.current;
    if (!el) return;
    const watch = new ResizeObserver(() => !reading.current && toEnd());
    watch.observe(el);
    return () => {
      watch.disconnect();
      reading.current = false;
    };
  }, [reading]);

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    const typed = command.trim();
    if (!typed || sending) return;
    setSending(true);
    setProblem(null);
    try {
      await send(typed);
      setCommand("");
    } catch (e) {
      setProblem(errorMessage(e));
    } finally {
      setSending(false);
    }
  }

  return (
    <div className={styles.console}>
      <div
        className={styles.lines}
        ref={scroller}
        onScroll={(e) => {
          const el = e.currentTarget;
          reading.current = el.scrollHeight - el.scrollTop - el.clientHeight > 40;
          if (!reading.current) setBelow(false);
        }}
      >
        {rows === null ? (
          <p className={styles.quiet}>Reading the console…</p>
        ) : rows.length === 0 ? (
          <p className={styles.quiet}>
            {running
              ? "Nothing said yet."
              : "Nothing yet. Start the server and its console appears here."}
          </p>
        ) : (
          rows.map((row) => <Line key={row.key} row={row} />)
        )}
      </div>
      {below && (
        <button
          className={clsx("btn", styles.toEnd)}
          onClick={() => {
            reading.current = false;
            setBelow(false);
            toEnd();
          }}
        >
          <ArrowDown size={14} />
          New lines
        </button>
      )}
      {problem && <p className={styles.problem}>{problem}</p>}
      <form className={styles.prompt} onSubmit={(e) => void submit(e)}>
        <input
          className="input"
          value={command}
          onChange={(e) => setCommand(e.target.value)}
          placeholder={running ? "Type a command" : "The server is stopped"}
          aria-label="Command"
          disabled={!running}
          enterKeyHint="send"
          autoCapitalize="none"
          autoCorrect="off"
          autoComplete="off"
          spellCheck={false}
        />
        <button
          className="btn btn-primary btn-icon"
          disabled={!running || !command.trim() || sending}
          aria-label="Send"
        >
          <SendHorizontal size={16} />
        </button>
      </form>
    </div>
  );
}
