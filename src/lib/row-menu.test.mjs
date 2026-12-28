// The right-click menu of a row is the row's own buttons, so what matters is
// that a button is called by the right words, that pressing the entry cannot
// press something else, and that every row says it is one.

import { test } from "node:test";
import assert from "node:assert/strict";
import { readdir, readFile } from "node:fs/promises";

import { itemsFrom, labelOf } from "./rowMenu.ts";

const text = (words) => ({ nodeType: 3, nodeName: "#text", textContent: words, childNodes: [] });
const el = (nodeName, ...childNodes) => ({ nodeType: 1, nodeName, childNodes });

/** As much of a button as the menu looks at. */
function button({ inside = [], aria = null, title = "", menuLabel, danger = false } = {}) {
  const made = {
    ...el("BUTTON", ...inside),
    title,
    dataset: menuLabel === undefined ? {} : { menuLabel },
    disabled: false,
    isConnected: true,
    classList: { contains: (name) => danger && name === "btn-danger" },
    getAttribute: (name) => (name === "aria-label" ? aria : null),
    getClientRects: () => [{}],
    querySelector: () => null,
    focus() {},
    pressed: 0,
    click() {
      made.pressed += 1;
    },
  };
  return made;
}

test("a button is called what it says, without the key printed in it", () => {
  const play = button({ inside: [el("svg"), text(" Play "), el("KBD", text("Ctrl+Enter"))] });
  assert.equal(labelOf(play), "Play");
  assert.equal(labelOf(button({ inside: [el("svg")], aria: "Delete Sodium" })), "Delete Sodium");
  assert.equal(labelOf(button({ inside: [text("Sodium")], menuLabel: "Open" })), "Open");
  assert.deepEqual(itemsFrom([button({ inside: [text("Sodium")], menuLabel: "" })]), []);
});

test("an entry goes grey where its button does, and says why", () => {
  const restore = button({ inside: [text("Restore")], title: "Stop the server first" });
  assert.equal(itemsFrom([restore])[0].note, undefined);
  restore.disabled = true;
  const [item] = itemsFrom([restore]);
  assert.equal(item.disabled, true);
  assert.equal(item.note, "Stop the server first");
});

test("an entry presses its button, and nothing else that button has become", () => {
  const start = button({ inside: [text("Start")] });
  const [item] = itemsFrom([start]);
  item.run();
  assert.equal(start.pressed, 1);

  // React reuses the element, so with the menu still open it can be Stop.
  start.childNodes = [text("Stop")];
  item.run();
  start.childNodes = [text("Start")];
  start.disabled = true;
  item.run();
  start.disabled = false;
  start.isConnected = false;
  item.run();
  assert.equal(start.pressed, 1);
});

test("every row with buttons on it has a menu", async () => {
  let rows = 0;
  for (const dir of ["../components/", "../views/", "../views/instance/", "../views/server/"]) {
    const at = new URL(dir, import.meta.url);
    for (const name of await readdir(at)) {
      if (!name.endsWith(".tsx")) continue;
      const source = await readFile(new URL(name, at), "utf8");
      for (const [tag] of source.matchAll(
        /<(?:div|article)\s+key=\{[^>]*?className=\{(?:clsx\(\s*)?styles\.(?:\w*[rR]ow|account)\b(?:[^>]|(?<==)>)*>/g,
      )) {
        rows += 1;
        assert.match(tag, /data-(?:menu|row)/, `${name} has a row with no menu:\n${tag}`);
      }
    }
  }
  assert.ok(rows >= 10, `only found ${rows} rows`);
});
