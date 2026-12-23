import type { PlanMod, PlanTarget, Project } from "./types";

/** Identity for a plan entry — the same key the backend de-duplicates on. */
export function modKey(mod: { provider: string; projectId: string }): string {
  return `${mod.provider}:${mod.projectId}`;
}

/** Identity for a target: its place in the list changes with every mod. */
export const targetKey = (t: PlanTarget) => `${t.loader}:${t.gameVersion}`;

/**
 * Where the picked target is in the list as ranked now, or the best one when
 * nothing is picked or what was picked is no longer offered.
 */
export function chosenTarget(
  targets: PlanTarget[] | undefined,
  picked: string | null,
): number {
  return Math.max(0, targets?.findIndex((t) => targetKey(t) === picked) ?? 0);
}

/**
 * The target last picked for each plan, so leaving a plan and coming back does
 * not put it back to the recommended one.
 *
 * Keyed by id, for the session only, as `InstanceView` keeps its last tab. Not
 * saved with the plan, which is defined by having no version of its own.
 */
export const lastPicked = new Map<string, string>();

/** The last thing asked for of each plan's file, settled either way. */
const lastTurn = new Map<string, Promise<unknown>>();

/**
 * Runs what it is given for one plan one at a time, in the order it was given.
 *
 * For anything that reads or writes a plan's file. A save looks CurseForge
 * entries up on Modrinth before it writes, so one can take far longer than the
 * next, and two sent at once could land the wrong way round with the older
 * list the one left on disk. One that fails does not stop those behind it.
 *
 * Kept here rather than by the screen, because a save outlives the screen that
 * asked for it: reading the plan again before it lands brings back what was
 * just taken off.
 */
export function inTurn<T>(id: string, job: () => Promise<T>): Promise<T> {
  const turn = (lastTurn.get(id) ?? Promise.resolve()).then(job);
  lastTurn.set(
    id,
    turn.catch(() => {}),
  );
  return turn;
}

/**
 * A search hit as a plan entry.
 *
 * Deliberately drops everything version-shaped. A plan records *which* mods,
 * and pinning a version here would quietly give it the one thing it is defined
 * by not having.
 */
export function planModFromProject(project: Project): PlanMod {
  return {
    provider: project.provider,
    projectId: project.id,
    name: project.name,
    slug: project.slug,
    iconUrl: project.iconUrl ?? null,
  };
}
