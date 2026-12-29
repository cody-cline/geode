// Servers on other computers. Their console is put together from two reads that
// overlap, and getting that wrong prints a line twice or loses one. And the phone
// app, which has files of its own that have to agree with the desktop's.

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

import { joined } from "../manage/lines.ts";

const say = (...lines) => lines.map((line) => ({ serverId: "s", line, stream: "out" }));

test("what both halves have is there once, in order", () => {
  assert.deepEqual(joined(say("a", "b", "c"), say("b", "c", "d")), say("a", "b", "c", "d"));
  assert.deepEqual(joined(say("a", "b"), say("a", "b")), say("a", "b"));
});

test("nothing is lost when the halves only touch, or one is empty", () => {
  assert.deepEqual(joined(say("a", "b"), say("c")), say("a", "b", "c"));
  assert.deepEqual(joined([], say("c")), say("c"));
  assert.deepEqual(joined(say("a"), []), say("a"));
});

test("a line that is the same in words is another one from the other stream", () => {
  const err = [{ serverId: "s", line: "a", stream: "err" }];
  assert.equal(joined(say("a"), err).length, 2);
});

test("the phone app has the desktop's version, and asks for no more than it needs", async () => {
  const read = (path) => readFile(new URL(`../../${path}`, import.meta.url), "utf8");
  const { version } = JSON.parse(await read("package.json"));
  assert.equal(JSON.parse(await read("mobile/src-tauri/tauri.conf.json")).version, version);
  assert.match(await read("mobile/src-tauri/Cargo.toml"), new RegExp(`^version = "${version}"$`, "m"));

  const manifest = await read("mobile/src-tauri/gen/android/app/src/main/AndroidManifest.xml");
  assert.deepEqual(
    [...manifest.matchAll(/<uses-permission android:name="([^"]+)"/g)].map((found) => found[1]),
    ["android.permission.INTERNET", "android.permission.CAMERA"],
  );
  // Or this phone's key goes into a copy at Google, and from there anywhere.
  assert.match(manifest, /android:allowBackup="false"/);
  assert.match(manifest, /android:dataExtractionRules=/);
});
