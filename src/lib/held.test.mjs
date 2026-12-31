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

/** The conditions any one of which turns off the button `press` is in. */
function whatTurnsOff(text, press) {
  assert.ok(text.includes(press), `no button does ${press}`);
  const from = text.lastIndexOf("<button", text.indexOf(press));
  const button = text.slice(from, text.indexOf("</button>", from));
  return (button.match(/disabled=\{([^}]*)\}/)?.[1] ?? "").split("||").map((part) => part.trim());
}

test("a job on this instance's worlds holds it, and nobody else's does", () => {
  assert.equal(instanceHeld(jobs("world-backup:survival:New World"), "survival"), true);
  // A folder name is the player's, so it may hold the separator.
  assert.equal(instanceHeld(jobs("world-copy:survival:a:b"), "survival"), true);
  assert.equal(instanceHeld(jobs("world-import:survival"), "survival"), true);
  assert.equal(instanceHeld(jobs("retarget:survival"), "survival"), true);
  assert.equal(instanceHeld(jobs("packupdate:survival"), "survival"), true);

  assert.equal(instanceHeld({}, "survival"), false);
  assert.equal(instanceHeld(jobs("world-backup:survival-2:home"), "survival"), false);
  // A world *called* what the instance is called is not the instance.
  assert.equal(instanceHeld(jobs("world-backup:creative:survival"), "survival"), false);
  // Its own launch is a different state with a different word on the button.
  assert.equal(instanceHeld(jobs("launch:survival"), "survival"), false);
  assert.equal(instanceHeld(jobs("server-backup:survival"), "survival"), false);
  // Play waits for what another computer sends, so it is not off meanwhile.
  assert.equal(instanceHeld(jobs("sync:survival"), "survival"), false);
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

test("every job the core holds an instance for is one this recognises", async () => {
  const commands = await source("../../src-tauri/src/commands.rs");
  const ids = [
    ...commands.matchAll(/format!\("(world-[a-z]+:[^"]*|retarget:[^"]*|packupdate:[^"]*)"\)/g),
  ].map((m) => m[1].replace("{id}", "survival").replace("{folder}", "home"));
  // Copy, back up, restore, import, delete, a re-target and a pack's update.
  // Renaming is one small write and reports nothing.
  assert.equal(ids.length, 7, `the core's own job ids: ${ids.join(", ")}`);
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
      // Two dialogs start the game too, each in answer to a Play that was
      // already let through.
      if (!text.includes("launchInstance(") || /^(OfflinePlay|OlderCopy)Modal/.test(name)) continue;
      pressed.push(name);
      const button = text.slice(text.indexOf("void launchInstance("));
      // An attribute on a button, or a field of the right-click menu's entry.
      const disabled = button.match(/disabled(?:=\{|: )([^},]*)/)?.[1] ?? "";
      // Two reasons the core refuses for: files are being changed here, and
      // another computer is playing the same instance.
      for (const [question, off] of [
        ["instanceHeld", (it) => it],
        ["playedElsewhere", (it) => `${it} !== undefined`],
      ]) {
        const asked = text.match(
          new RegExp(`const (\\w+) = (?:useStore\\(\\((?:s|st)\\) =>[^;]*)?${question}\\(`),
        )?.[1];
        assert.ok(asked, `${name} starts the game without asking ${question}`);
        assert.ok(
          disabled.split("||").some((part) => part.trim() === off(asked)),
          `${name} asks and then leaves the button on: disabled={${disabled}}`,
        );
      }
    }
  }
  assert.ok(pressed.length >= 4, `only found ${pressed.join(", ")}`);
});

test("a server is not offered a start while a backup is going back over it", async () => {
  // The id is the core's to choose, so it is read off the core.
  const control = await source("../../src-tauri/src/server/control.rs");
  const id = control.match(/format!\("(server-restore:\{id\})"\)/)?.[1].replace("{id}", "smp");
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
    const offWhile = whatTurnsOff(text, press);
    assert.ok(offWhile.includes("restoring"), `${view} leaves Start on through a restore`);
  }
});

test("a button for what the core would refuse is off while it would", async () => {
  const server = await source("../views/ServerView.tsx");
  const settings = await source("../views/instance/SettingsTab.tsx");
  const pack = await source("../components/PackUpdateModal.tsx");
  // What `ServerRegistry` refuses a restore for, as far as this screen knows:
  // a start pressed anywhere else has no job of its own to go by.
  const restore = whatTurnsOff(server, 'setConfirming({ kind: "restore", info })');
  for (const because of ["restoring", "starting", "server.running"]) {
    assert.ok(restore.includes(because), `Restore stays on while ${because}`);
  }
  assert.match(server, /<BackupsPane server=\{server\} starting=\{busy\} \/>/);
  assert.ok(whatTurnsOff(server, "onClick={take}").includes("restoring"), "Back up now stays on");
  // A duplicate copies the worlds the game has open, and a pack's update
  // replaces its mods.
  assert.ok(
    whatTurnsOff(settings, "onClick={duplicate}").includes("instance.running"),
    "Duplicate stays on while the game runs",
  );
  assert.ok(
    whatTurnsOff(pack, "onClick={apply}").includes("instance.running"),
    "Update stays on while the game runs",
  );
});

// Backing up a world takes minutes and the next one's button is right below,
// so two at once is ordinary. One value for "what is busy" forgot the first as
// the second began, and whichever finished first turned both back on.
test("one world's backup says nothing about another's", async () => {
  const worlds = await source("../views/instance/WorldsTab.tsx");
  // Every change is made to what is there, and nothing puts it to one key.
  assert.deepEqual(worlds.match(/setBusy\(.*/g), [
    "setBusy((now) => [...now, key]);",
    "setBusy((now) => now.filter((other) => other !== key));",
    "setBusy((now) => [...now, backup.name]);",
    "setBusy((now) => now.filter((other) => other !== backup.name));",
  ]);
  assert.doesNotMatch(worlds, /busy [!=]==/);
  assert.ok(whatTurnsOff(worlds, "api.backUpWorld(").includes("busy.includes(world.folder)"));

  // Nor about a dialog opened while it ran: a name half typed for one world
  // was thrown away when the backup of another finished.
  const from = worlds.indexOf("async function run<T>(");
  const run = worlds.slice(from, worlds.indexOf("\n  }\n", from));
  assert.match(run, /setAsking\(\(now\) => \(now === asked \? null : now\)\);/);
  assert.doesNotMatch(run, /close\(\)/);
});

// And in Browse, where the next mod is one row down and pressing Install on
// both is what somebody filling an instance does.
test("installing one mod says nothing about another", async () => {
  const browse = await source("../views/Browse.tsx");
  assert.deepEqual(browse.match(/setInstalling\(.*/g), [
    "setInstalling((now) => [...now, id]);",
    "setInstalling((now) => now.filter((other) => other !== id));",
  ]);
  assert.match(browse, /<ProjectCard[\s\S]{0,600}?busy=\{installing\.includes\(project\.id\)\}/);
  const begun = browse.match(/\bbegan\(project\.id\);/g).length;
  assert.ok(begun >= 5, `only ${begun} installs say they began`);
  assert.equal(browse.match(/\bended\(project\.id\)/g).length, begun, "one never says it ended");
});
