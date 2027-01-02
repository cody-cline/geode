import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

import { homeAddress } from "./homeNetwork.ts";

const read = (path) => readFile(new URL(path, import.meta.url), "utf8");

test("an address is four numbers and a port, or the longer kind in brackets", () => {
  assert.equal(homeAddress(" 192.168.1.20:3306 "), "192.168.1.20:3306");
  assert.equal(homeAddress("[fd12:3456::1]:80"), "[fd12:3456::1]:80");
  for (const not of ["", "192.168.1.20", "192.168.1.20:", "192.168.1.20:0", "192.168.1.20:70000",
    "192.168.1:80", "192.168.1.256:80", "192.168.01.2:80", "nas.local:80", "http://192.168.1.20:80", "fd12::1:80"]) {
    assert.equal(homeAddress(not), null, not);
  }
});

// An address allowed from the popup is saved while the Settings tab can be open
// behind it. Its own copy of the settings would otherwise be saved over that.
test("the Settings tab keeps up with an address allowed somewhere else", async () => {
  const view = await read("../views/ServerView.tsx");
  assert.match(
    view,
    /useEffect\(\s*\(\) => setDraft\(\(was\) => \(\{ \.\.\.was, homeAllowed: server\.settings\.homeAllowed \}\)\),\s*\[server\.settings\.homeAllowed\],/,
  );
});

// The box that stops the popup has to have a way back, and what it stops telling
// of has to be somewhere.
test("never asking again can be undone, and the list stays in the server's Settings", async () => {
  assert.match(await read("./types.ts"), /askAboutRefused: boolean;/);
  assert.match(await read("../components/RefusedModal.tsx"), /askAboutRefused: false/);
  assert.match(await read("../views/Settings.tsx"), /askAboutRefused: e\.target\.checked/);
  const list = await read("../components/HomeNetwork.tsx");
  assert.match(list, /listServerRefused/);
  assert.doesNotMatch(list, /askAboutRefused/);
});
