import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

import { placeOf, placeOfJob } from "./where.ts";

const read = (path) => readFile(new URL(path, import.meta.url), "utf8");

test("a server's id says which computer it is on", () => {
  assert.deepEqual(placeOf("survival"), { host: null, id: "survival" });
  assert.deepEqual(placeOf("survival@a-b"), { host: "a-b", id: "survival" });
});

test("and so does the name of a job, as the host itself knows it", () => {
  assert.deepEqual(placeOfJob("server:survival"), { host: null, id: "server:survival" });
  assert.deepEqual(placeOfJob("updates"), { host: null, id: "updates" });
  assert.deepEqual(placeOfJob("server-content:survival@a-b:AANobbMI"), {
    host: "a-b",
    id: "server-content:survival:AANobbMI",
  });
});

// A server's page is one page wherever the server is, so whatever it asks for has
// to be something a host can do. A command left out of that list works for a
// server here and fails for the same server moved, which nothing else would say.
test("everything a server's page asks for can be done on a host", async () => {
  const known = (await read("../../src-tauri/src/server/control.rs"))
    .split("calls! {")[1]
    .split("\n}\n")[0];
  const does = new Set([...known.matchAll(/^ {4}(\w+)\(/gm)].map(([, name]) => name));
  assert.ok(does.size > 50, `only found ${does.size} in control.rs`);
  // Sent another way: with bytes from this computer, or not at all.
  const otherwise = new Set(["add_local_server_content", "set_server_image", "server_folder"]);

  const api = await read("./api.ts");
  const missing = [];
  for (const screen of [
    "../views/ServerView.tsx",
    "../views/server/ContentTab.tsx",
    "../views/server/PlayersTab.tsx",
    "../views/server/Properties.tsx",
    "../views/server/ShareTab.tsx",
    "../components/DeleteServerModal.tsx",
    "../components/HomeNetwork.tsx",
    "../components/RefusedModal.tsx",
    "../components/RenameModal.tsx",
  ]) {
    for (const [, call] of (await read(screen)).matchAll(/\bapi\s*\.\s*(\w+)/g)) {
      const body = api.split(new RegExp(`\\n  ${call}: `))[1]?.split(/\n  (?:\/\*\*|\/\/|\w+:)/)[0] ?? "";
      const command = body.match(/\binvoke<[^(]*>\(\s*"(\w+)"/)?.[1];
      if (!command || !/\(\s*id\b/.test(body)) continue;
      if (/instance/.test(command)) continue;
      if (!does.has(command) && !otherwise.has(command)) missing.push(`${call} (${command})`);
    }
  }
  assert.deepEqual([...new Set(missing)], []);
});
