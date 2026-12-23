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

import {
  chosenTarget,
  editPlan,
  inTurn,
  openScreens,
  pickVersion,
  putBack,
  targetKey,
} from "./plan.ts";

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

// Two mods removed quickly were two saves at once. The first could be the
// slower, and then it wrote last: the second mod was back in the plan, on disk
// and on screen.
test("a slow save does not land after the one made after it", async () => {
  const save = (job) => inTurn("a-plan", job);
  const disk = [];
  const write = (list, ms) => async () => {
    await new Promise((done) => setTimeout(done, ms));
    disk.push(list);
    return list;
  };

  const first = save(write("without Create", 30));
  const second = save(write("without Create or Jade", 0));
  assert.deepEqual(await Promise.all([first, second]), [
    "without Create",
    "without Create or Jade",
  ]);
  assert.deepEqual(disk, ["without Create", "without Create or Jade"]);

  // One that fails says so to whoever asked, and does not hold up the next.
  const failed = save(async () => {
    throw new Error("disk full");
  });
  const after = save(write("renamed", 0));
  await assert.rejects(failed, /disk full/);
  assert.equal(await after, "renamed");

  // Another plan's file is another matter, and does not wait for this one's.
  let landed = false;
  const slow = save(async () => {
    await new Promise((done) => setTimeout(done, 30));
    landed = true;
  });
  await inTurn("another-plan", async () => {});
  assert.equal(landed, false);
  await slow;
});

// The Undo on a removed mod stays up for twelve seconds, and leaving the plan
// and opening it again takes two. The screen that offered it is gone by then,
// and it went on working from that screen's copy of the plan: whatever had been
// added since was written over, and the screen now open never heard of it.
test("an Undo pressed after the plan was opened again undoes one thing", async () => {
  const mod = (projectId) => ({ provider: "modrinth", projectId, name: projectId });
  const names = (plan) => plan.mods.map((m) => m.projectId);
  const plan = (...ids) => ({ id: "p", name: "P", mods: ids.map(mod) });
  const undo = (now) => putBack(now, mod("jade"), 1);
  let disk = plan("create", "sodium");
  const file = {
    getPlan: async () => disk,
    savePlan: async (next) => (disk = next),
  };

  // Nothing open on it: what is on disk is the plan.
  await editPlan("p", undo, file);
  assert.deepEqual(names(disk), ["create", "jade", "sodium"]);
  // Pressed when the mod has been added again by hand, it is not there twice.
  await editPlan("p", undo, file);
  assert.deepEqual(names(disk), ["create", "jade", "sodium"]);

  // A screen open on it has a list that may not have been saved yet, and makes
  // the change as it would one of its own.
  let shown = plan("create", "sodium", "lithium");
  let loaded = true;
  const screen = {
    edit: (change) => {
      if (loaded) shown = change(shown) ?? shown;
      return loaded;
    },
    show: (next) => (shown = next),
  };
  openScreens.set("p", screen);
  disk = plan("untouched");
  await editPlan("p", undo, file);
  assert.deepEqual(names(shown), ["create", "jade", "sodium", "lithium"]);
  assert.deepEqual(names(disk), ["untouched"]);

  // One still reading the plan has no list to change. It is shown the result.
  loaded = false;
  disk = plan("create", "sodium");
  await editPlan("p", undo, file);
  assert.deepEqual(names(disk), ["create", "jade", "sodium"]);
  assert.equal(shown, disk);
  openScreens.delete("p");

  // A plan deleted meanwhile is not written back by an Undo of one of its mods.
  file.getPlan = async () => {
    throw new Error("no plan called p");
  };
  file.savePlan = async () => assert.fail("a deleted plan was saved");
  await assert.rejects(editPlan("p", undo, file), /no plan called p/);
});

// The functions above are only worth testing if the screen is what calls them.
test("the plan screen holds the pick by name, and saves in turn", async () => {
  const view = await readFile(new URL("../views/PlanView.tsx", import.meta.url), "utf8");
  assert.match(view, /const chosen = chosenTarget\(resolution\?\.targets, picked\);/);
  assert.match(view, /useState<string \| null>\(\(\) => lastPicked\.get\(id\) \?\? null\)/);
  // Nothing forgets a pick but another one. The complaint was a line that put
  // the choice back to the first target as each new ranking arrived.
  assert.deepEqual(view.match(/setPicked\(.*|lastPicked\.(?!get).*/g), [
    "setPicked(targetKey(option));",
    "lastPicked.set(id, targetKey(option));",
  ]);

  // Every reach for the plan's file waits its turn. The read too: a save can
  // outlive the visit that asked for it, and a plan opened again before it
  // landed had the removed mods back. And a build, which reads the file itself.
  assert.match(view, /inTurn\(id, async \(\) => \{\s*const loaded = await api\.getPlan\(id\);/);
  assert.match(view, /await inTurn\(id, \(\) => api\.savePlan\(next\)\);/);
  assert.match(view, /const allSaved = \(\) => inTurn\(id, async \(\) => \{\}\);/);
  assert.match(view, /await allSaved\(\);\s*const report = await api\.buildPlan\(/);
  assert.match(view, /await allSaved\(\);\s*const report = await api\.createServerFromPlan\(/);
  // An older save's answer still holds the mod taken off after it was sent.
  assert.match(view, /if \(seq === saveSeq\.current\) setPlan\(saved\);/);

  // The way back from a removal goes to whichever screen is open when it is
  // pressed, so it holds nothing of the screen that offered it.
  const removal = view.slice(view.indexOf("const removeMod ="), view.indexOf("const openMod ="));
  assert.match(removal, /editPlan\(id, \(now\) => putBack\(now, removed, index\), api\)/);
  assert.doesNotMatch(removal, /latest\.current/);
  assert.match(view, /openScreens\.set\(id, screen\);/);

  // A new plan can be given a deleted one's id, so a pick that outlived its
  // plan would open somebody else's list on a target nobody chose for it. And
  // a save that landed after the delete would write the plan back.
  const list = await readFile(new URL("../views/Plans.tsx", import.meta.url), "utf8");
  assert.match(list, /await inTurn\(plan\.id, \(\) => api\.deletePlan\(plan\.id\)\);\s*lastPicked\.delete\(plan\.id\);/);
});

test("picking a version changes that mod alone, and picking none undoes it", () => {
  const create = { provider: "modrinth", projectId: "create", name: "Create" };
  const jade = { provider: "modrinth", projectId: "jade", name: "Jade" };
  const plan = { id: "p", mods: [create, jade] };
  const old = { id: "abc", number: "0.5.1" };

  const picked = pickVersion(plan, "modrinth:create", old);
  assert.deepEqual(picked.mods, [{ ...create, version: old }, jade]);
  assert.equal(pickVersion(picked, "modrinth:create", null).mods[0].version, null);

  // Nothing to save: it is on that version already, or not on the plan.
  assert.equal(pickVersion(picked, "modrinth:create", { ...old }), null);
  assert.equal(pickVersion(plan, "modrinth:create", null), null);
  assert.equal(pickVersion(plan, "modrinth:gone", old), null);
});
