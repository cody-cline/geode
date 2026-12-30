// What the screens say of an instance that is on two computers, and the two
// things Play does about it: it is off while the other one plays, and it asks
// before it starts from an older copy.

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

import { isBehind, peerLine, playedElsewhere, syncChip, syncSentence } from "./sync.ts";

const source = (path) => readFile(new URL(path, import.meta.url), "utf8");

const STATES = ["same", "copying", "waiting", "away", "playing", "behind", "failed"];
const NOW = new Date(2026, 11, 30, 9, 5);
const LAST_NIGHT = new Date(2026, 11, 29, 21, 14).toISOString();

const stands = (state, more = {}) => ({ state, with: "Laptop", since: null, problem: null, ...more });

test("nothing is said while both are the same, or of an instance only this one has", () => {
  for (const sync of [undefined, stands("same", { since: LAST_NIGHT })]) {
    assert.equal(syncChip(sync), null);
    assert.equal(syncSentence(sync, NOW), null);
  }
  // Away is most evenings, so it is a line on the instance's page and no more.
  assert.equal(syncChip(stands("away")), null);
});

test("each other state has a few words and a sentence that names the computer", () => {
  const chips = Object.fromEntries(STATES.map((state) => [state, syncChip(stands(state))?.label]));
  assert.deepEqual(chips, {
    same: undefined,
    copying: "Copying",
    waiting: "Not on Laptop yet",
    away: undefined,
    playing: "On Laptop now",
    behind: "Laptop has newer",
    failed: "Could not copy",
  });
  for (const state of STATES.filter((s) => s !== "same")) {
    const said = syncSentence(stands(state), NOW);
    assert.match(said, /Laptop/, state);
    assert.match(said, /^[A-Z].*\.$/, state);
    assert.doesNotMatch(said, /null|undefined|Invalid|—/, state);
  }
  assert.equal(
    syncSentence(stands("failed", { problem: "The disk here is full." }), NOW),
    "The disk here is full. Geode keeps trying.",
  );
});

test("when it was is said the way a person would", () => {
  const away = (since, now = NOW) => syncSentence(stands("away", { since }), now);
  assert.match(
    away(LAST_NIGHT),
    /^Same as Laptop when it was last here, yesterday at (21:14|9:14\sPM)\.$/,
  );
  // Ten hours is still yesterday once midnight has passed, and today before it.
  assert.match(away(LAST_NIGHT, new Date(2026, 11, 29, 23, 59)), /, today at /);
  assert.match(away(new Date(2026, 11, 24, 18, 0).toISOString()), /, on \D*24\D* at /);
  assert.equal(away(null), "Same as Laptop when it was last here.");
});

test("Play is off for one state and asks first for one other", () => {
  assert.deepEqual(STATES.filter((s) => playedElsewhere(stands(s)) !== undefined), ["playing"]);
  assert.match(playedElsewhere(stands("playing")), /Laptop/);
  assert.deepEqual(STATES.filter((s) => isBehind(stands(s))), ["behind"]);
  assert.equal(playedElsewhere(undefined), undefined);
  assert.equal(isBehind(undefined), false);
});

test("the line under the switch does not claim more than is known", () => {
  const peer = (more = {}) => ({
    id: "a", name: "Laptop", on: true, connected: true, lastSynced: LAST_NIGHT, problem: null, ...more,
  });
  const both = { one: stands("same"), two: stands("same") };
  assert.equal(peerLine(peer(), both, NOW), "Both have the same instances.");
  assert.equal(peerLine(peer(), { ...both, two: stands("copying") }, NOW), "Copying now.");
  // Another computer's instances say nothing about this one.
  assert.equal(
    peerLine(peer(), { ...both, two: stands("copying", { with: "Attic" }) }, NOW),
    "Both have the same instances.",
  );
  for (const [who, all] of [
    [peer({ connected: false }), both],
    [peer(), { ...both, two: stands("playing") }],
    [peer(), { ...both, two: stands("failed") }],
  ]) {
    assert.match(peerLine(who, all, NOW), /^Both had the same instances yesterday at /);
  }
  assert.equal(peerLine(peer({ lastSynced: null }), {}, NOW), "Nothing has been copied yet.");
  assert.equal(
    peerLine(peer({ problem: "Turn this on on Laptop too." }), both, NOW),
    "Turn this on on Laptop too.",
  );
});

// In the one function every Play button goes through, so none can forget it.
test("no launch gets past the question about an older copy", async () => {
  const actions = await source("./actions.ts");
  const from = actions.indexOf("export async function launchInstance(");
  const launch = actions.slice(from, actions.indexOf("\n}\n", from));
  const asks = launch.indexOf("if (!anyway && olderCopyAsked(instance, offline)) return;");
  assert.ok(asks > 0 && asks < launch.indexOf("api.launchInstance("), "it starts and then asks");
  assert.match(launch, /api\.launchInstance\(instance\.id, undefined, offline, anyway\)/);

  // The answer outlives a sign-in that fails after it, or it is asked twice.
  const offline = await source("../components/OfflinePlayModal.tsx");
  assert.match(offline, /launchInstance\(instance, true, request\.anyway\)/);
});

test("only a computer is offered the same instances, and the phone app nothing of it", async () => {
  const devices = await source("../components/DevicesSettings.tsx");
  assert.match(devices, /device\.kind === "computer" && \(\s*<SameInstances/);
  assert.doesNotMatch(await source("../manage/Computers.tsx"), /syncWith|syncAllow|sync"/);
});
