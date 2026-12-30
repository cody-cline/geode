import type { InstanceSync, SyncPeer } from "./types";

/**
 * What the screens say of an instance that is on two computers. Words only, and
 * no JSX, so `npm test` can run it.
 */

/** "today at 21:14", "yesterday at 21:14", "on 28 December at 21:14". */
function day(input: string, now: Date): string {
  const then = new Date(input);
  const midnight = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  // Rounded, because a day on which the clocks change is not 24 hours long.
  const ago = Math.round((midnight(now) - midnight(then)) / 86_400_000);
  const date =
    ago === 0
      ? "today"
      : ago === 1
        ? "yesterday"
        : `on ${then.toLocaleDateString([], { day: "numeric", month: "long" })}`;
  return `${date} at ${then.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}`;
}

/** The few words beside its name, or null where there is nothing to do about it. */
export function syncChip(
  sync: InstanceSync | undefined,
): { label: string; warn: boolean } | null {
  switch (sync?.state) {
    case "playing":
      return { label: `On ${sync.with} now`, warn: false };
    case "copying":
      return { label: "Copying", warn: false };
    case "waiting":
      return { label: `Not on ${sync.with} yet`, warn: false };
    case "behind":
      return { label: `${sync.with} has newer`, warn: true };
    case "failed":
      return { label: "Could not copy", warn: true };
    default:
      return null;
  }
}

/** The same in a sentence, or null while both are the same. */
export function syncSentence(
  sync: InstanceSync | undefined,
  now = new Date(),
): string | null {
  if (!sync) return null;
  const { with: other, problem } = sync;
  const since = sync.since && day(sync.since, now);
  switch (sync.state) {
    case "same":
      return null;
    case "copying":
      return `Copying what changed between this computer and ${other}. Play waits until it is done.`;
    case "waiting":
      return `What changed here${since ? ` since ${since}` : ""} is not on ${other} yet. Open Geode there to copy it.`;
    case "away":
      return `Same as ${other} when it was last here${since ? `, ${since}` : ""}.`;
    case "playing":
      return `Being played on ${other} now. You can play here when it is closed there.`;
    case "behind":
      return `The newest copy is on ${other}${since ? `, since ${since}` : ""}. Open Geode there to bring it here.`;
    case "failed":
      return `${problem ?? `Could not copy what changed between this computer and ${other}.`} Geode keeps trying.`;
  }
}

/**
 * Why Play is off: the other computer is playing it, and two games in one world
 * would each write over the other. Undefined while it is not.
 */
export function playedElsewhere(sync: InstanceSync | undefined): string | undefined {
  return sync?.state === "playing" ? (syncSentence(sync) ?? undefined) : undefined;
}

/** Whether Play has to ask first, because what is here is the older copy. */
export function isBehind(sync: InstanceSync | undefined): sync is InstanceSync {
  return sync?.state === "behind";
}

/** The line under a switch that is on: how things stand with that computer. */
export function peerLine(
  peer: SyncPeer,
  instances: Record<string, InstanceSync>,
  now = new Date(),
): string {
  if (peer.problem) return peer.problem;
  const states = Object.values(instances)
    .filter((sync) => sync.with === peer.name)
    .map((sync) => sync.state);
  if (peer.connected && states.includes("copying")) return "Copying now.";
  if (!peer.lastSynced) return "Nothing has been copied yet.";
  if (peer.connected && states.every((state) => state === "same")) {
    return "Both have the same instances.";
  }
  return `Both had the same instances ${day(peer.lastSynced, now)}.`;
}
