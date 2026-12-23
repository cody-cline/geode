/** How many lines of a stack say where. The rest are React's. */
const NEAREST = 6;

/**
 * What Geode's own log is told about something thrown in the window: what it
 * said, and where it was.
 *
 * `stack` is React's list of the components it was inside, for a throw a
 * boundary caught. An error carries a list of its own, and WebKit and WebView2
 * write theirs differently; only V8 repeats the message at the top.
 *
 * Nothing is cut short here but the stack. The core does that, where it also
 * takes the secrets out, and half of one is not known for what it is.
 */
export function crashLine(thrown: unknown, stack?: string | null): string {
  const error = thrown instanceof Error ? thrown : null;
  const where = (stack ?? error?.stack ?? "")
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => /^at |@/.test(line))
    .slice(0, NEAREST);
  return [said(thrown), where.join(" ")].filter(Boolean).join(" · ");
}

function said(thrown: unknown): string {
  try {
    // An `Error` prints its own name in front of its message.
    return String(thrown);
  } catch {
    // An object with no prototype has nothing to print it with.
    return "something that cannot be printed";
  }
}
