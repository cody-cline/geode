import type { ProgressEvent } from "./types";

/**
 * Whether Geode is part-way through copying or changing files this instance's
 * game would open, going by the jobs it has reported.
 *
 * The backend refuses a launch for as long as that lasts (`GameRegistry::hold`
 * in `state.rs`), so a Play button that stays lit through it is offering a
 * press that can only fail. This is the screen's half: the same answer, read
 * off the jobs already in the store, before anybody presses anything.
 *
 * `retarget`, `packupdate` and every `world-…` job hold their instance. A
 * finished one does not, though the store keeps it a moment longer so its bar
 * can be seen to fill.
 *
 * In a `.ts` with no JSX for the reason `mcversion.ts` is: `npm test` can run
 * it.
 */
export function instanceHeld(
  progress: Record<string, ProgressEvent>,
  instanceId: string,
): boolean {
  return Object.values(progress).some((job) => {
    // `world-backup:<instance>:<folder>`. A folder may hold a colon of its
    // own; an instance's id never does.
    const [kind, instance] = job.id.split(":");
    return (
      !job.done &&
      instance === instanceId &&
      (kind === "retarget" || kind === "packupdate" || kind.startsWith("world-"))
    );
  });
}

/**
 * The same question of a server: whether a backup is being put back over it,
 * which the backend refuses a start for (`ServerRegistry::claim_restore`).
 */
export function serverRestoring(
  progress: Record<string, ProgressEvent>,
  serverId: string,
): boolean {
  return progress[`server-restore:${serverId}`]?.done === false;
}

/** Why a Play button is off while an instance is held. */
export const HELD_SAYS =
  "Geode is still copying or changing this instance's files. Play when it has finished.";

/** Why a Start button is off while a server is being restored. */
export const RESTORING_SAYS =
  "A backup is still being restored over this server. Start it when that has finished.";
