// Whether a Play button is offered while Geode is copying or rewriting the
// instance behind it. The backend refuses that launch — a world zipped while
// the game writes it is a torn copy that reads as a good one — and a button
// that stays lit through a ten-minute backup is offering a press that can only
// fail.
//
// Two halves. `held.ts` has no JSX, so Node can run it. What it cannot see is
// the job ids the core really sends or whether a button asks it anything, so
// those are read out of the files that hold them.

import { test } from "node:test";
import assert from "node:assert/strict";
import { readdir, readFile } from "node:fs/promises";

import { instanceHeld, serverRestoring } from "./held.ts";

const at = (path) => new URL(path, import.meta.url);
const source = (path) => readFile(at(path), "utf8");

/** The store's map, holding these jobs. */
function jobs(...ids) {
  return Object.fromEntries(
    ids.map((id) => [id, { id, stage: "", detail: "", current: 0, total: 0, done: false, error: null }]),
  );
}

test("a job on this instance's worlds holds it, and nobody else's does", () => {
  assert.equal(instanceHeld(jobs("world-backup:survival:New World"), "survival"), true);
  // A folder name is the player's, so it may hold the separator.
  assert.equal(instanceHeld(jobs("world-copy:survival:a:b"), "survival"), true);
  assert.equal(instanceHeld(jobs("world-import:survival"), "survival"), true);
  assert.equal(instanceHeld(jobs("retarget:survival"), "survival"), true);

  assert.equal(instanceHeld({}, "survival"), false);
  assert.equal(instanceHeld(jobs("world-backup:survival-2:home"), "survival"), false);
  // A world *called* what the instance is called is not the instance.
  assert.equal(instanceHeld(jobs("world-backup:creative:survival"), "survival"), false);
  // Its own launch is a different state with a different word on the button.
  assert.equal(instanceHeld(jobs("launch:survival"), "survival"), false);
  assert.equal(instanceHeld(jobs("server-backup:survival"), "survival"), false);
});

test("a job that is over holds nothing, though the store still shows it", () => {
  const map = jobs("world-backup:survival:home");
  map["world-backup:survival:home"].done = true;
  assert.equal(instanceHeld(map, "survival"), false);

  // One of two over is one of two still going: they are separate jobs because
  // the folder is in the id, which is the only reason this can tell.
  Object.assign(map, jobs("world-backup:survival:nether"));
  assert.equal(instanceHeld(map, "survival"), true);
});

test("every world job the core starts is one this recognises", async () => {
  const commands = await source("../../src-tauri/src/commands.rs");
  const ids = [...commands.matchAll(/format!\("(world-[a-z]+:[^"]*|retarget:[^"]*)"\)/g)].map(
    (m) => m[1].replace("{id}", "survival").replace("{folder}", "home"),
  );
  // Copy, back up, restore, import, delete, and a re-target. Renaming is one
  // small write and reports nothing.
  assert.equal(ids.length, 6, `the core's own job ids: ${ids.join(", ")}`);
  for (const id of ids) {
    assert.equal(instanceHeld(jobs(id), "survival"), true, `${id} does not hold its instance`);
  }
});

test("every button that starts the game asks", async () => {
  const pressed = [];
  for (const dir of ["../components/", "../views/", "../views/instance/"]) {
    for (const name of await readdir(at(dir))) {
      if (!name.endsWith(".tsx")) continue;
      const text = await source(dir + name);
      // The dialog that offers offline play starts the game too, in answer to
      // a launch that was already let through and failed later.
      if (!text.includes("launchInstance(") || name === "OfflinePlayModal.tsx") continue;
      pressed.push(name);
      const button = text.slice(text.indexOf("void launchInstance("));
      const disabled = button.match(/disabled=\{([^}]*)\}/)?.[1] ?? "";
      const asked = text.match(/const (\w+) = useStore\(\((?:s|st)\) =>[^;]*instanceHeld\(/)?.[1];
      assert.ok(asked, `${name} starts the game without asking whether the instance is held`);
      assert.ok(
        disabled.split("||").some((part) => part.trim() === asked),
        `${name} asks and then leaves the button on: disabled={${disabled}}`,
      );
    }
  }
  assert.ok(pressed.length >= 4, `only found ${pressed.join(", ")}`);
});

test("a server is not offered a start while a backup is going back over it", async () => {
  // The id is the core's to choose, so it is read off the core.
  const commands = await source("../../src-tauri/src/commands.rs");
  const id = commands.match(/format!\("(server-restore:\{id\})"\)/)?.[1].replace("{id}", "smp");
  assert.ok(id, "restoring a server backup no longer reports a job this can name");
  const map = jobs(id);
  assert.equal(serverRestoring(map, "smp"), true);
  assert.equal(serverRestoring(map, "smp-2"), false);
  assert.equal(serverRestoring(jobs("server-backup:smp"), "smp"), false);
  map[id].done = true;
  assert.equal(serverRestoring(map, "smp"), false);

  for (const [view, press] of [
    ["ServerView.tsx", "void start(server)"],
    ["Servers.tsx", "data-launch\n"],
  ]) {
    const text = await source(`../views/${view}`);
    assert.match(text, /const restoring = useStore\(\(s\) => serverRestoring\(/, view);
    // The button the press is in, from its tag to the end of its `title`.
    const from = text.lastIndexOf("<button", text.indexOf(press));
    const button = text.slice(from, text.indexOf("</button>", from));
    const disabled = button.match(/disabled=\{([^}]*)\}/)?.[1] ?? "";
    assert.ok(
      disabled.split("||").some((part) => part.trim() === "restoring"),
      `${view} leaves Start on through a restore: disabled={${disabled}}`,
    );
  }
});
