import type {
  Plan,
  PlanMod,
  PlanTarget,
  PlanVersion,
  Project,
} from "./types";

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
 * saved with the plan, which has no Minecraft version of its own.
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

/** What a plan becomes, or null when there is nothing to change. */
type PlanEdit = (plan: Plan) => Plan | null;

/** Puts a mod back in the place it had, unless it is on the plan already. */
export function putBack(plan: Plan, mod: PlanMod, index: number): Plan | null {
  if (plan.mods.some((m) => modKey(m) === modKey(mod))) return null;
  const mods = [...plan.mods];
  mods.splice(index, 0, mod);
  return { ...plan, mods };
}

/** Holds a mod to one version, or with null goes back to the newest that fits. */
export function pickVersion(
  plan: Plan,
  key: string,
  version: PlanVersion | null,
): Plan | null {
  const mod = plan.mods.find((m) => modKey(m) === key);
  if (!mod || (mod.version?.id ?? null) === (version?.id ?? null)) return null;
  return {
    ...plan,
    mods: plan.mods.map((m) => (m === mod ? { ...m, version } : m)),
  };
}

export interface PlanScreen {
  /** Make a change as one of its own, or false while the plan is still being read. */
  edit: (change: PlanEdit) => boolean;
  /** Show the plan as it was just saved. */
  show: (plan: Plan) => void;
}

/** The screen open on each plan. */
export const openScreens = new Map<string, PlanScreen>();

/**
 * Changes a plan from outside its screen: an Undo outlives the screen that
 * offered it, and by the time it is pressed the plan may be open again with
 * other changes made to it, or not be open at all.
 *
 * Through the open screen where there is one, because its list is ahead of the
 * file until a save lands. Otherwise in the file, in turn.
 */
export async function editPlan(
  id: string,
  change: PlanEdit,
  file: {
    getPlan: (id: string) => Promise<Plan>;
    savePlan: (plan: Plan) => Promise<Plan>;
  },
): Promise<void> {
  if (openScreens.get(id)?.edit(change)) return;
  const saved = await inTurn(id, async () => {
    const next = change(await file.getPlan(id));
    return next && file.savePlan(next);
  });
  if (saved) openScreens.get(id)?.show(saved);
}

/**
 * A search hit as a plan entry.
 *
 * Deliberately drops everything version-shaped. A plan records *which* mods,
 * and a version is on one only where somebody picked it.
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
