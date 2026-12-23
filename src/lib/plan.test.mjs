// Which target a plan is being built towards, on a list that is ranked again
// every time a mod is added or taken off.
//
// The choice was once a place in the list. Taking one mod off worked the
// targets out again and put the choice back to the first of them, so somebody
// who had picked NeoForge 1.21.1 and removed the mod that stood in its way was
// quietly building Forge instead.

import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";

import { chosenTarget, targetKey } from "./plan.ts";

const target = (loader, gameVersion) => ({ loader, gameVersion });

const before = [
  target("forge", "1.20.1"),
  target("forge", "1.20"),
  target("neoforge", "1.21.1"),
];

test("a picked target stays picked when removing a mod ranks the list again", () => {
  const picked = targetKey(before[2]);
  assert.equal(chosenTarget(before, picked), 2);

  // The mod in its way is gone, so it moves to the front.
  assert.equal(chosenTarget([before[2], before[0], before[1]], picked), 0);
  // Or another target passes it.
  const passed = [target("fabric", "1.21.1"), ...before];
  assert.equal(chosenTarget(passed, picked), 3);
  // Same version on another loader, same loader on another version: neither is
  // the one that was picked.
  assert.equal(
    chosenTarget([target("fabric", "1.21.1"), target("neoforge", "1.21.4"), before[2]], picked),
    2,
  );
});

test("with nothing picked, or the pick no longer offered, it is the best one", () => {
  assert.equal(chosenTarget(before, null), 0);
  assert.equal(chosenTarget(before, "fabric:1.16.5"), 0);
  assert.equal(chosenTarget([], "fabric:1.16.5"), 0);
  assert.equal(chosenTarget(undefined, "fabric:1.16.5"), 0);
});

// The functions above are only worth testing if the screen is what calls them.
test("the plan screen holds the pick by name, and past leaving the plan", async () => {
  const view = await readFile(new URL("../views/PlanView.tsx", import.meta.url), "utf8");
  assert.match(view, /const chosen = chosenTarget\(resolution\?\.targets, picked\);/);
  assert.match(view, /useState<string \| null>\(\(\) => lastPicked\.get\(id\) \?\? null\)/);
  assert.match(view, /lastPicked\.set\(id, /);

  // A new plan can be given a deleted one's id, so a pick that outlived its
  // plan would open somebody else's list on a target nobody chose for it.
  const list = await readFile(new URL("../views/Plans.tsx", import.meta.url), "utf8");
  assert.match(list, /await api\.deletePlan\(plan\.id\);\s*lastPicked\.delete\(plan\.id\);/);
});
