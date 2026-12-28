// Run with `npm test` (Node 22.18 or newer, which strips the types from
// update.ts itself). Plain JavaScript on purpose, the same as share.test.mjs:
// the project has no test runner and no Node typings, and TypeScript leaves
// .mjs files out of its check.

import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmod, mkdir, mkdtemp, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import {
  checkFailedLine,
  panelHint,
  panelLine,
  plainNotes,
  putOffLine,
  updateLine,
} from "./update.ts";

const status = (extra = {}) => ({
  current: "0.1.0",
  configured: true,
  available: null,
  notes: null,
  skipped: null,
  blocked: null,
  ...extra,
});

test("a build with no key still says which version it is running, and that it will not install one", () => {
  const line = updateLine(status({ configured: false }));
  assert.equal(line.tone, "ok");
  // A check did run — off the public releases API, which needs no key — so
  // this says what it found. It used to say only "this build cannot update
  // itself", which answered a question nobody had asked instead of the one
  // they had.
  assert.match(line.title, /0\.1\.0 is up to date/);
  assert.match(line.detail, /will not download or replace anything/);
  assert.match(line.detail, /releases page/);
});

test("a build with no key is told what is out, and that fetching it is its own job", () => {
  const line = updateLine(status({ configured: false, available: "0.2.0" }));
  assert.match(line.title, /0\.2\.0/);
  assert.match(line.detail, /0\.1\.0/);
  // The whole point of this half: say what is out. And the whole point of the
  // key: this is the one mode that must not claim it will install anything.
  assert.match(line.detail, /will not download or replace anything/);
  assert.match(line.detail, /run it yourself/);
  assert.doesNotMatch(line.title, /ready to install/);
  assert.doesNotMatch(line.detail, /Install downloads it/);
  assert.doesNotMatch(line.detail, /restarts/);
});

test("a waiting update names both versions and says what Install would do", () => {
  const line = updateLine(status({ available: "0.2.0" }));
  assert.match(line.title, /0\.2\.0/);
  assert.match(line.detail, /0\.1\.0/);
  assert.match(line.detail, /signed/);
  assert.match(line.detail, /restarts/);
});

test("nothing newer reads as up to date, on the version actually running", () => {
  const line = updateLine(status());
  assert.equal(line.tone, "ok");
  assert.match(line.title, /0\.1\.0 is up to date/);
});

test("a skipped version is said out loud, so a skip is not a one-way door", () => {
  const line = updateLine(status({ skipped: "0.2.0" }));
  assert.match(line.title, /0\.2\.0 is being skipped/);
  assert.match(line.detail, /stop skipping/);
});

test("an update waiting outranks a note about an older one that was skipped", () => {
  const line = updateLine(status({ available: "0.3.0", skipped: "0.2.0" }));
  assert.match(line.title, /0\.3\.0 is ready/);
});

test("the up-to-date line owns up to the check Geode makes at every start", () => {
  const line = updateLine(status());
  // It used to say only that Geode looks when this screen opens and when you
  // press Check again, which read as "it does not contact GitHub unless I am
  // on this screen" — and a cold start had already asked.
  assert.match(line.detail, /starts/);
  // Still true and still worth saying: nothing is on a timer.
  assert.match(line.detail, /schedule/);
});

test('"Not now" stops the panel describing an Install button it has hidden', () => {
  const line = putOffLine("0.2.0", true);
  assert.match(line.title, /0\.2\.0/);
  // The bug: the ready-to-install line stayed on screen with the buttons gone,
  // so the panel explained an Install nobody could find.
  assert.doesNotMatch(line.title, /ready to install/);
  assert.doesNotMatch(line.detail, /Install downloads it/);
  // And there has to be a way back that is not a fresh network check.
  assert.match(line.detail, /Show it again/);
  assert.match(line.detail, /next time/);
});

test('"Not now" in a build with no key names the link that comes back, not Install', () => {
  // Reachable only since a keyless build started comparing versions: before
  // that `available` was always null without a key, so this line could not be
  // drawn there at all. What "Show it again" brings back in that panel is the
  // releases-page link, and naming Install would name the one control it
  // deliberately does not have.
  const line = putOffLine("0.2.0", false);
  assert.match(line.detail, /Show it again/);
  assert.match(line.detail, /releases page/);
  assert.doesNotMatch(line.detail, /Install/);
});

test("a check that failed says so, rather than that it is still looking", () => {
  const line = checkFailedLine("error sending request for url (https://github.com)");
  assert.equal(line.tone, "warn");
  assert.match(line.title, /Could not check/);
  assert.doesNotMatch(line.title, /Looking for/);
  // What went wrong, ended as a sentence, plus both ways out — the panel used
  // to offer neither, because every button was gated on a status it never got.
  assert.match(line.detail, /error sending request for url \(https:\/\/github\.com\)\./);
  assert.match(line.detail, /Check again/);
  assert.match(line.detail, /releases page/);
});

test("a check that failed outranks the answer the last one gave", () => {
  // The bug this orders around: a failure does not clear the status, so a
  // second check that cannot reach GitHub left "up to date" on screen — a
  // green tick over a question nobody answered. Rate limited, offline, or a
  // 404 before the first release exists all land here.
  const line = panelLine({
    status: status(),
    failure: "returned HTTP 403 Forbidden",
    putOff: false,
  });
  assert.equal(line.tone, "warn");
  assert.match(line.title, /Could not check/);
  assert.doesNotMatch(line.title, /up to date/);
  assert.doesNotMatch(line.detail, /Nothing newer has been published/);
});

test("the panel reads as still looking only before any answer has arrived", () => {
  const looking = panelLine({ status: null, failure: null, putOff: false });
  assert.match(looking.title, /Looking for a newer Geode/);

  // And each of the other three states in its own order.
  assert.match(
    panelLine({ status: status({ available: "0.2.0" }), failure: null, putOff: true }).title,
    /waiting until you want it/,
  );
  assert.match(
    panelLine({ status: status({ available: "0.2.0" }), failure: null, putOff: false }).title,
    /ready to install/,
  );
  assert.match(
    panelLine({ status: status(), failure: null, putOff: false }).title,
    /up to date/,
  );
});

test("the hint says nothing at all until a check has said which build this is", () => {
  // `configured` is only ever known from a status, and a failed check leaves
  // none — offline, rate limited, or the 404 the releases API answers until
  // the first release exists. The bug was choosing the signed paragraph for
  // that case, so a build with no key (which is every build shipped so far)
  // read that Geode "replaces nothing until you press Install" and "replaces
  // the AppImage you are running" underneath a panel with no Install on it.
  assert.equal(panelHint(null), null);
});

test("each half of the feature gets the paragraph that describes it", () => {
  const signed = panelHint(status());
  assert.match(signed, /press Install/);
  assert.match(signed, /AppImage you are running/);

  const notify = panelHint(status({ configured: false }));
  assert.match(notify, /no updater/);
  assert.match(notify, /nothing here downloads, replaces or restarts/);
  assert.doesNotMatch(notify, /press Install/);
  assert.doesNotMatch(notify, /AppImage you are running/);
});

test("the popup shows what changed, without the page's Markdown or its downloads", () => {
  const notes =
    "Rename your servers.\n\n## What's new\n\n- **Rename a server.** See [Settings](https://example.com).\n\n" +
    "## Download\n\n- [Geode-windows.exe](https://example.com/x.exe)\n";
  assert.equal(
    plainNotes(notes),
    "Rename your servers.\n\nWhat's new\n\n• Rename a server. See Settings.",
  );
  assert.equal(plainNotes(null), "");
});

test("a newer version is asked about at start, and can be skipped there", async () => {
  const read = (path) => readFile(new URL(path, import.meta.url), "utf8");
  assert.match(await read("./store.ts"), /if \(status\.available\) set\(\{ update: status \}\)/);
  assert.match(await read("../App.tsx"), /<UpdateModal status=\{update\}/);
  const popup = await read("../components/UpdateModal.tsx");
  assert.match(popup, /patchConfig\(\{ skippedUpdate: /);
  // It arrives by itself, so an Enter meant for something else must not be
  // what replaces Geode.
  assert.match(popup.split("void install()")[0], /data-enter="never"/);
});

// The invariant below lives in a file `npm test` cannot run — there is no DOM
// and no React renderer under it — so it is checked where it is written, the
// way blocked.test.mjs checks the version list's Install button.
test("a build that cannot verify an update is never given a button that installs one", async () => {
  for (const [path, end] of [
    ["../views/Settings.tsx", "Not now"],
    ["../components/UpdateModal.tsx", "</Modal>"],
  ]) {
    const source = await readFile(new URL(path, import.meta.url), "utf8");
    const before = source.split("void install()")[0];
    assert.ok(before.length < source.length, `${path} no longer installs an update`);
    // Whatever guards the Install button has to be the key: with no key there is
    // no signature to check a download against and no plugin to check one with,
    // so a build without one must not be able to start an install at all. The
    // backend refuses it too, but a button that only ever errors is its own bug.
    // Matched with its opening brace, because the negation is the mistake this
    // is here to catch and `status.configured` on its own is a substring of
    // `!status.configured`: searching for the bare name found the same
    // characters inside an inverted guard and read the arms as unchanged, so
    // flipping one character handed the keyless build the Install button with
    // this test still green.
    const guard = before.lastIndexOf("{status.configured ? (");
    assert.ok(
      guard > 0,
      "the Install button is not inside a `{status.configured ? (` branch, so a build with " +
        "no updater key can press it",
    );

    // And the other half of the same ternary opens the releases page instead.
    const after = source.slice(source.indexOf("void install()"));
    assert.match(
      after.slice(0, after.indexOf(end)),
      /openUrl\(RELEASES_URL\)/,
      "a build with no key is offered nothing in place of Install",
    );
  }
});

// scripts/sign-release.mjs, run whole: throwaway keys, the real signer from
// node_modules, and a stand-in for `gh` that answers from a folder and writes
// down what it was asked. Linux only, like the script.
const root = join(import.meta.dirname, "../..");
const COMMIT = "a".repeat(40);
const GH = `#!/usr/bin/env node
const fs = require("fs");
const args = process.argv.slice(2);
const dir = process.env.FAKE_GH;
fs.appendFileSync(dir + "/calls", args.join(" ") + "\\n");
const answers = JSON.parse(fs.readFileSync(dir + "/answers.json", "utf8"));
if (args[0] === "api") {
  const [, , , kind] = args[1].split(/[/?]/);
  console.log(JSON.stringify(answers[kind]));
} else if (args[0] === "run") {
  console.log(JSON.stringify(answers.runs));
} else if (args[1] === "download") {
  const to = args[args.indexOf("--dir") + 1];
  args.forEach((arg, i) => {
    if (args[i - 1] === "--pattern") fs.copyFileSync(dir + "/draft/" + arg, to + "/" + arg);
  });
} else {
  for (const file of args.filter((arg) => arg.startsWith("/"))) {
    fs.copyFileSync(file, dir + "/uploaded/" + file.split("/").pop());
  }
}
`;

async function signRelease(t, { change = () => {}, trusts = "right", input = "yes\nsecret\n" } = {}) {
  const dir = await mkdtemp(join(tmpdir(), "geode-sign-test-"));
  t.after(() => rm(dir, { recursive: true }));
  for (const name of ["bin", "draft", "uploaded"]) await mkdir(join(dir, name));
  await writeFile(join(dir, "bin/gh"), GH);
  await chmod(join(dir, "bin/gh"), 0o755);
  for (const name of ["right", "other"]) {
    const made = spawnSync(
      join(root, "node_modules/.bin/tauri"),
      ["signer", "generate", "--ci", "-p", "secret", "-w", join(dir, name)],
      { encoding: "utf8" },
    );
    assert.equal(made.status, 0, made.stderr);
  }

  const files = [
    "Geode_0.2.0_amd64.AppImage",
    "Geode_0.2.0_amd64.deb",
    "Geode-0.2.0-1.x86_64.rpm",
    "Geode_0.2.0_x64-setup.exe",
    "Geode_0.2.0_universal.app.tar.gz",
  ];
  for (const name of files) await writeFile(join(dir, "draft", name), `the bytes of ${name}`);
  await writeFile(join(dir, "draft/geode.pub"), await readFile(join(dir, `${trusts}.pub`)));

  const answers = {
    releases: [
      {
        tag_name: "v0.2.0",
        draft: true,
        target_commitish: COMMIT,
        html_url: "https://github.com/cody-cline/geode/releases/tag/untagged-1",
        body: "Servers can be run headless.",
        assets: ["geode.pub", ...files].map((name) => ({
          name,
          uploader: { login: "github-actions[bot]" },
        })),
      },
    ],
    git: [],
    commits: {
      sha: COMMIT,
      commit: { message: "Bump to 0.2.0", author: { name: "somebody", date: "2026-12-24" } },
    },
    runs: [
      {
        displayTitle: "Release v0.2.0",
        headSha: COMMIT,
        status: "completed",
        conclusion: "success",
        url: "https://github.com/cody-cline/geode/actions/runs/7",
      },
    ],
  };
  change(answers);
  await writeFile(join(dir, "answers.json"), JSON.stringify(answers));

  const env = {
    ...process.env,
    PATH: `${join(dir, "bin")}:${process.env.PATH}`,
    FAKE_GH: dir,
    TAURI_SIGNING_PRIVATE_KEY_PATH: join(dir, "right"),
  };
  delete env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD;
  const ran = spawnSync(process.execPath, [join(root, "scripts/sign-release.mjs"), "v0.2.0"], {
    encoding: "utf8",
    input,
    env,
  });
  return {
    ...ran,
    calls: await readFile(join(dir, "calls"), "utf8"),
    uploaded: (await readdir(join(dir, "uploaded"))).sort(),
    read: (name) => readFile(join(dir, "uploaded", name), "utf8"),
  };
}

const linux = { skip: process.platform !== "linux" };

test("signing a draft uploads a manifest naming every platform, and publishes nothing", linux, async (t) => {
  const signed = await signRelease(t);
  assert.equal(signed.status, 0, signed.stderr);
  // What the owner said yes to.
  assert.ok(signed.stdout.includes(COMMIT));
  assert.match(signed.stdout, /actions\/runs\/7/);
  assert.equal(signed.stdout.match(/sha256 [0-9a-f]{64}/g).length, 5);

  assert.equal(signed.uploaded.length, 6);
  const manifest = JSON.parse(await signed.read("latest.json"));
  assert.equal(manifest.version, "0.2.0");
  assert.equal(manifest.notes, "Servers can be run headless.");
  assert.deepEqual(Object.keys(manifest.platforms).sort(), [
    "darwin-aarch64",
    "darwin-x86_64",
    "linux-x86_64",
    "linux-x86_64-deb",
    "linux-x86_64-rpm",
    "windows-x86_64",
  ]);
  const { signature, url } = manifest.platforms["linux-x86_64"];
  assert.equal(
    url,
    "https://github.com/cody-cline/geode/releases/download/v0.2.0/Geode_0.2.0_amd64.AppImage",
  );
  assert.equal(signature, await signed.read("Geode_0.2.0_amd64.AppImage.sig"));
  // Where the updater reads the version `requireSignedVersion` asks for.
  assert.match(Buffer.from(signature, "base64").toString(), /^trusted comment: .*\tversion:0\.2\.0$/m);

  assert.doesNotMatch(signed.calls, /release (edit|create)|--draft/);
  // A push is named after its commit, and a commit can be called "Release v0.2.0".
  assert.match(signed.calls, /^run list .*--event workflow_dispatch/m);
});

test("a release with no Mac version is signed without one", linux, async (t) => {
  const signed = await signRelease(t, { change: ({ releases }) => releases[0].assets.pop() });
  assert.equal(signed.status, 0, signed.stderr);
  assert.match(signed.stdout, /no Mac version/);
  const { platforms } = JSON.parse(await signed.read("latest.json"));
  assert.deepEqual(Object.keys(platforms).sort(), [
    "linux-x86_64",
    "linux-x86_64-deb",
    "linux-x86_64-rpm",
    "windows-x86_64",
  ]);
});

test("nothing is uploaded when the draft is not what it should be", linux, async (t) => {
  const refused = async (why, options) => {
    const { status, stderr, uploaded } = await signRelease(t, options);
    assert.equal(status, 1, `${why}: signed anyway`);
    assert.match(stderr, why);
    assert.deepEqual(uploaded, []);
  };
  await refused(/already published/, { change: ({ releases }) => (releases[0].draft = false) });
  await refused(/built from b{40}/, { change: ({ runs }) => (runs[0].headSha = "b".repeat(40)) });
  // The installers are built beside the checks, so this is what waits for them.
  await refused(/did not succeed/, { change: ({ runs }) => (runs[0].conclusion = "failure") });
  await refused(/No run of the release workflow/, { change: (answers) => (answers.runs = []) });
  await refused(/by somebody, not by the release workflow/, {
    change: ({ releases }) => (releases[0].assets[1].uploader.login = "somebody"),
  });
  await refused(/has no Geode_0\.2\.0_x64-setup\.exe/, {
    change: ({ releases }) => releases[0].assets.splice(4, 1),
  });
  await refused(/Nothing was signed/, { input: "no\n" });
  await refused(/could not be signed/, { input: "yes\nwrong\n" });
  // Built with somebody else's public key, so this one's signatures are no use.
  await refused(/An installed Geode would refuse/, { trusts: "other" });
});
