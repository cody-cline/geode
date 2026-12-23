// The two error boundaries, and why a test has to hold them.
//
// React unmounts the entire tree when a render throws and nothing catches it.
// On the web that leaves a blank tab and an address bar to reload from; Geode
// is a Tauri window, so it leaves a rectangle of `--bg` with no address bar,
// no reload, no menu and no way out but killing the process. For months there
// was no boundary anywhere in this app and nothing noticed, because the only
// thing that reveals it is a crash — which is exactly the shape of defect a
// test exists for.
//
// Both placements are load-bearing and they do different jobs. The one inside
// `<main>` is keyed by route, which is the whole recovery: a screen that
// throws leaves the sidebar alive, and going anywhere else gives the boundary
// a new key, so React remounts it and the next screen draws. Remove the key
// and the error panel becomes permanent until the process is restarted, which
// is most of the way back to where this started. The outer one catches a
// throw in the frame itself — the sidebar, the dock, a toast — where there is
// nothing left to navigate with.
//
// Checked by reading the files, like `shortcuts.test.mjs` and
// `retarget.test.mjs` beside it: `npm test` has no DOM and no React renderer,
// so the boundary cannot be made to catch anything here.

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

import { crashLine } from "./crash.ts";

async function source(path) {
  return readFile(new URL(path, import.meta.url), "utf8");
}

test("a screen that throws cannot take the window with it", async () => {
  const app = await source("../App.tsx");
  assert.match(app, /import ErrorBoundary from/);

  // Inside `<main>`, so the sidebar survives it. Outside `<main>` the panel
  // would replace the navigation it tells people to use.
  const main = app.indexOf("<main");
  const closed = app.indexOf("</main>");
  assert.ok(main > 0 && closed > main, "App.tsx no longer has a <main>");
  const inside = app.slice(main, closed);
  assert.match(inside, /<ErrorBoundary/, "the routed screens are not inside a boundary");

  // Keyed by route. Without this the panel outlives the screen that threw.
  assert.match(inside, /<ErrorBoundary key=\{routeKey\(route\)\}>/);
  // And the key tells two instances apart, or a throw drawing one leaves the
  // other showing the error when it is picked.
  assert.match(app, /function routeKey[\s\S]{0,400}?"id" in route/);
});

test("a throw in the frame cannot take the window with it either", async () => {
  const main = await source("../main.tsx");
  assert.match(main, /import ErrorBoundary from/);
  // Around everything, including the palette page, which is also a render.
  assert.match(main, /<ErrorBoundary whole>/);
});

test("the panel says what is true and names a way forward", async () => {
  const boundary = await source("../components/ErrorBoundary.tsx");

  // The claim a person needs first, and the one this app makes everywhere
  // else it reports a failure: the data is not what broke.
  assert.match(boundary, /Nothing has been changed or removed/);

  // Two different ways out, because the two placements leave different things
  // on screen. Offering the sidebar when there is no sidebar would be the
  // same lie as the empty states this app has spent a month removing.
  assert.match(boundary, /pick another screen in the sidebar/);
  assert.match(boundary, /Reopen Geode/);

  // The error's own words. Without them a bug report says "it went blank".
  assert.match(boundary, /error\.message/);

  // No "Try again". Every other failure panel in this app has one because a
  // read can be re-run; a render that threw would throw the same way, and a
  // button that does nothing is worse than no button. Measured on what is
  // drawn, not on the file: the comment above `render` says this in words and
  // would otherwise be the thing failing the test that holds it.
  const drawn = boundary.slice(boundary.indexOf("render() {"));
  assert.ok(
    !/Try again/.test(drawn),
    "a retry on a render that threw would repeat the throw",
  );
});

// The log is the file somebody sends in with a bug, and for months the one kind
// of failure that is certainly Geode's own never reached it: the panel said it
// had what a bug report needs, on a screen, once, and the console it also went
// to is one nobody has open.
test("a crash says what was thrown and where, whatever was thrown", () => {
  // As WebKit writes a stack on Linux and macOS, and as WebView2 does.
  const thrown = new TypeError("null is not an object");
  thrown.stack = "PlanView@tauri://localhost/assets/index.js:9:41\nmap@[native code]\n";
  assert.equal(
    crashLine(thrown),
    "TypeError: null is not an object · PlanView@tauri://localhost/assets/index.js:9:41 map@[native code]",
  );
  thrown.stack = "TypeError: null is not an object\n    at PlanView (http://tauri.localhost/a.js:9:41)";
  assert.equal(
    crashLine(thrown),
    "TypeError: null is not an object · at PlanView (http://tauri.localhost/a.js:9:41)",
  );

  // React knows which screens it was inside, which the error itself does not.
  assert.equal(
    crashLine(thrown, "\n    at PlanView (a.js:1:2)\n    at main\n    at App (a.js:3:4)"),
    "TypeError: null is not an object · at PlanView (a.js:1:2) at main at App (a.js:3:4)",
  );
  // The nearest few say where. The rest are React.
  const deep = Array.from({ length: 40 }, (_, n) => `at F${n} (a.js:1:${n})`).join("\n");
  assert.ok(crashLine(thrown, deep).endsWith("at F5 (a.js:1:5)"));

  // A command's refusal nobody caught is a string, and is passed on in its own
  // words: the log has it already, and that is how it can tell.
  assert.equal(crashLine("no room on disk"), "no room on disk");
  assert.equal(crashLine(undefined), "undefined");
  // Not something the handler for a crash may throw at.
  assert.equal(crashLine(Object.create(null)), "something that cannot be printed");
});

test("every crash in the window is handed to Geode's own log", async () => {
  const boundary = await source("../components/ErrorBoundary.tsx");
  assert.match(boundary, /api\.logWindowFailure\(crashLine\(error, info\.componentStack\)\);/);

  // What no boundary sees: a press, a timer, a promise nobody waited for.
  const main = await source("../main.tsx");
  const drawn = main.indexOf(".render(");
  for (const [event, thrown] of [
    ["error", "e.error ?? e.message"],
    ["unhandledrejection", "e.reason"],
  ]) {
    const at = main.indexOf(`window.addEventListener("${event}", (e) =>`);
    assert.ok(at > 0 && at < drawn, `nothing listens for ${event} before the first render`);
    assert.ok(main.slice(at, drawn).includes(`api.logWindowFailure(crashLine(${thrown}))`), event);
  }

  // It fails quietly. A rejection nobody caught is what brought us here, and
  // reporting that one the same way would never end.
  const api = await source("./api.ts");
  assert.match(api, /invoke<void>\("log_window_failure", \{ message \}\)\.catch\(\(\) => \{\}\)/);
});
