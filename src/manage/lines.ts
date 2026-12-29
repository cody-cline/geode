import type { ServerLine } from "../lib/types";

/**
 * One console out of two halves: what the server had said when it was asked
 * (`recent`), and what has arrived since the socket opened (`live`), which is
 * before the asking, so the end of the one can be the start of the other.
 *
 * The longest overlap wins. Lines carry no number, so a server that says the
 * same line over and over cannot be told from one that said it twice, and
 * showing it once too few is the side to be wrong on.
 */
export function joined(recent: ServerLine[], live: ServerLine[]): ServerLine[] {
  const same = (a: ServerLine, b: ServerLine) =>
    a.line === b.line && a.stream === b.stream;
  for (let n = Math.min(recent.length, live.length); n > 0; n--) {
    const from = recent.length - n;
    if (live.slice(0, n).every((line, i) => same(line, recent[from + i]))) {
      return [...recent, ...live.slice(n)];
    }
  }
  return [...recent, ...live];
}
