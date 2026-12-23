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
