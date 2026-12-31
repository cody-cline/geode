// Run with `npm test` (Node 22.18 or newer, which strips the types from
// share.ts itself). Plain JavaScript on purpose: the project has no test
// runner and no Node typings, and TypeScript leaves .mjs files out of its
// check.

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { readFile } from "node:fs/promises";

import {
  OLD_ADDRESS_LABEL,
  addressChangedLine,
  arrivalLine,
  authorDefault,
  configChoices,
  copiedByReason,
  existingLine,
  exportSummary,
  forbiddenAsTyped,
  forbiddenLabel,
  forbiddenPlayerHint,
  forbiddenRuleHint,
  gameAddressHint,
  groupNote,
  UNNAMEABLE_GROUPS,
  UNNAMEABLE_NOTE,
  joinInput,
  joinStep,
  linkAddress,
  linkKind,
  linkPendingReason,
  linksPointAtOldAddress,
  listenLine,
  localAddressHint,
  lastSyncLine,
  listingLine,
  movedSetting,
  nextJoin,
  nextPack,
  nothingToPushHint,
  pickingSettingsHint,
  clientFilesHint,
  refusedSettingLine,
  settingsRowNote,
  wholeConfigHint,
  outcomeLine,
  packStep,
  publicLinkLine,
  pushingHint,
  parsePort,
  readOutHint,
  replacedPasswordBody,
  routerLine,
  serverSettingsHint,
  settingsFact,
  settingsLine,
  signInLine,
  stoppedLine,
  verificationLine,
  whenPlayersGetChanges,
  yourSetting,
} from "./share.ts";

function status(mapping, extra = {}) {
  return {
    mode: "auto",
    detected: null,
    asking: false,
    listening: true,
    port: 25590,
    listenError: null,
    unsandboxed: null,
    firewall: null,
    retry: null,
    mapping,
    address: null,
    localAddress: null,
    fingerprint: "ab".repeat(32),
    ...extra,
  };
}

/** Manual router setup, which is the only way to be listening with the mapping off. */
const manual = (extra = {}) => status({ state: "off" }, { mode: "manual", ...extra });

const mapped = (reachability, extra = {}) => ({
  state: "mapped",
  externalIp: "203.0.113.7",
  port: 25590,
  reachability,
  ...extra,
});

test("a port must be a whole number a user can listen on", () => {
  assert.equal(parsePort("25590"), 25590);
  assert.equal(parsePort(" 25590 "), 25590);
  assert.equal(parsePort("1024"), 1024);
  assert.equal(parsePort("65535"), 65535);
  for (const bad of ["1023", "80", "0", "65536", "99999", "-1", "25590.5", "1e4", "0x6000", "", "  ", "port"]) {
    assert.equal(parsePort(bad), null, `${JSON.stringify(bad)} should be refused`);
  }
});

test("a link is sent as a link, trimmed", () => {
  const form = { mode: "link", link: "  geode://join?addr=a:1&code=X&pin=00  ", address: "", code: "" };
  assert.deepEqual(joinInput(form), { link: "geode://join?addr=a:1&code=X&pin=00" });
  assert.equal(joinInput({ ...form, link: "   " }), null);
});

test("an address needs a code before it can be looked up", () => {
  const form = { mode: "address", link: "", address: " play.example.com ", code: " GEODE-AAAAA-BBBBB " };
  assert.deepEqual(joinInput(form), { address: "play.example.com", code: "GEODE-AAAAA-BBBBB" });
  assert.equal(joinInput({ ...form, code: "" }), null);
  assert.equal(joinInput({ ...form, address: "" }), null);
});

test("a link pasted into the address box keeps its fingerprint", () => {
  const link = "GEODE://join?addr=203.0.113.7:25590&code=X&pin=ab";
  assert.deepEqual(joinInput({ mode: "address", link: "", address: link, code: "" }), { link });
  const web = "https://cody-cline.github.io/geode-join/#join?addr=203.0.113.7:25590&code=X&pin=ab";
  assert.deepEqual(joinInput({ mode: "address", link: "", address: web, code: "" }), { link: web });
});

test("the same link twice leaves the open dialog alone", () => {
  const open = nextJoin(null, "geode://join?code=A", 1);
  assert.deepEqual(open, { seq: 1, link: "geode://join?code=A" });
  assert.equal(nextJoin(open, "geode://join?code=A", 2), open);
});

test("a different link replaces the open dialog", () => {
  const open = nextJoin(null, "geode://join?code=A", 1);
  const next = nextJoin(open, "geode://join?code=B", 2);
  assert.notEqual(next, open);
  assert.deepEqual(next, { seq: 2, link: "geode://join?code=B" });
});

test("asking to join by hand does not wipe a dialog already open", () => {
  const open = nextJoin(null, "geode://join?code=A", 1);
  assert.equal(nextJoin(open, null, 2), open);
  assert.deepEqual(nextJoin(null, null, 3), { seq: 3, link: null });
});

/** What a lookup shows, from a server this player may already have joined. */
const preview = (existing = null) => ({
  info: { name: "Survival", mcVersion: "1.21.1", loader: "fabric", loaderVersion: "0.16.9", mods: 3, serverKind: "fabric" },
  address: "203.0.113.7:25590",
  verified: "pinned",
  link: { address: { kind: "direct", host: "203.0.113.7", port: 25590 }, code: "GEODE-AAAAA-BBBBB", pin: "ab".repeat(32) },
  existing,
});

const outcome = (problems) => ({ instance: { id: "survival", name: "Survival" }, problems });

test("an import that made an instance never offers to import again", () => {
  // Problems and all: a second import would be a second instance, not a fix.
  const partial = outcome(["1 file(s) in this server's pack have to be fetched by hand: create-cf.jar"]);
  assert.equal(joinStep(preview(), partial), "done");
  assert.equal(joinStep(preview({ id: "survival", name: "Survival" }), partial), "done");
  assert.equal(joinStep(null, partial), "done");
});

test("a server already joined offers its instance before another import", () => {
  assert.equal(joinStep(preview({ id: "survival", name: "Survival" }), null), "openExisting");
  assert.equal(joinStep(preview(), null), "import");
  assert.equal(joinStep(null, null), "lookUp");
});

/** An instance a lookup matched, with the two facts that decide what is said about it. */
const already = (passwordChanged, certificateChanged) => ({
  id: "survival",
  name: "Survival",
  passwordChanged,
  certificateChanged,
});

test("somebody joining without an account is told before they import", () => {
  const line = signInLine(0, false);
  assert.equal(line.title, "Sign in before you play");
  assert.match(line.detail, /can import this now/);
  assert.match(line.detail, /Microsoft account that owns it/);

  assert.equal(signInLine(1, false), null);
  // A list that could not be read is not an empty one: the account may be there.
  assert.equal(signInLine(0, true), null);
});

test("an instance offered instead of a second import says what opening it does", () => {
  const same = existingLine(already(false, false));
  assert.equal(same.tone, "info");
  assert.equal(same.title, "Already joined as Survival");
  assert.match(same.detail, /already in that instance/);

  // A new password to save, from the machine the instance already knows.
  const newPassword = existingLine(already(true, false));
  assert.equal(newPassword.tone, "info");
  assert.match(newPassword.detail, /password has changed/);
  assert.doesNotMatch(newPassword.detail, /certificate/);

  // And from a machine holding a certificate it has never seen: the same
  // offer, with the fact that tells an admin's reinstall from someone else
  // answering at that address.
  const stranger = existingLine(already(true, true));
  assert.equal(stranger.tone, "warn");
  assert.match(stranger.detail, /different certificate/);
  assert.match(stranger.detail, /only if this link came from the admin/);

  // A certificate is worth nothing to weigh where opening saves no link.
  assert.deepEqual(existingLine(already(false, true)), same);
});

test("a finished import's problems are counted, and not offered as a retry", () => {
  const one = outcomeLine(outcome(["create-cf.jar needs your CurseForge API key"]));
  assert.equal(one.tone, "warn");
  assert.match(one.title, /^Imported Survival, with a problem$/);
  assert.match(outcomeLine(outcome(["a", "b"])).title, /with 2 problems$/);
  assert.match(one.detail, /second instance/);
});

test("a public mapping is the only one that promises a connection", () => {
  const promise = /can download this server's pack/i;
  const ok = routerLine(status(mapped("public")), false);
  assert.equal(ok.tone, "ok");
  assert.match(ok.detail, promise);
  assert.match(ok.detail, /203\.0\.113\.7:25590/);

  for (const reachability of ["cgnat", "doubleNat", "noIpv4"]) {
    const line = routerLine(status(mapped(reachability)), false);
    assert.notEqual(line.tone, "ok", reachability);
    assert.doesNotMatch(line.detail, promise, reachability);
    assert.doesNotMatch(line.title, /open on your router/i, reachability);
  }
});

test("carrier-grade NAT says players cannot connect and what to do instead", () => {
  const line = routerLine(status(mapped("cgnat")), false);
  assert.equal(line.tone, "bad");
  assert.match(line.title, /cannot reach/i);
  assert.match(line.detail, /tunnel/i);
  assert.match(line.detail, /Public address/);

  // Already set: say it is in use rather than send them to set it again.
  const set = routerLine(status(mapped("cgnat")), true);
  assert.doesNotMatch(set.detail, /put its address under Public address/);
  assert.match(set.detail, /public address instead/i);
});

test("double NAT names the other router and the port to forward on it", () => {
  const line = routerLine(status(mapped("doubleNat", { externalIp: "192.168.1.20" })), false);
  assert.match(line.title, /another router/i);
  assert.match(line.detail, /192\.168\.1\.20/);
  assert.match(line.detail, /25590/);
});

test("double NAT says how long a change out there takes to show up", () => {
  // The mapper reads the external address again at half the lease, and manual
  // detection asks again on the same half hour, so an admin who has bridged
  // the modem waits rather than going back through Settings.
  const opened = routerLine(status(mapped("doubleNat", { externalIp: "192.168.1.20" })), false);
  assert.match(opened.detail, /half an hour/);
  const byHand = routerLine(manual({ detected: { ip: "192.168.1.2", reachability: "doubleNat" } }), false);
  assert.match(byHand.detail, /half an hour/);
  // And that they need not wait it out, since there is now a button.
  assert.match(opened.detail, /ask it again now/);
  assert.match(byHand.detail, /ask it again now/);
});

test("double NAT does not promise that forwarding alone makes a link", () => {
  // The inner router goes on reporting its private address after the outer one
  // forwards the port, so no link appears until the public IP is set by hand.
  const line = routerLine(status(mapped("doubleNat", { externalIp: "192.168.1.20" })), false);
  assert.match(line.detail, /public IP under Public address in Settings/);
  assert.match(line.detail, /bridge mode/);

  const set = routerLine(status(mapped("doubleNat", { externalIp: "192.168.1.20" })), true);
  assert.doesNotMatch(set.detail, /put your public IP/);
  assert.match(set.detail, /bridge mode/);
});

test("a router that reported an unreachable address is not said to have reported none", () => {
  const cases = [
    ["cgnat", "100.64.1.2"],
    ["doubleNat", "192.168.1.2"],
    ["noIpv4", "0.0.0.0"],
  ];
  for (const [reachability, externalIp] of cases) {
    const reason = linkPendingReason(status(mapped(reachability, { externalIp })), false);
    assert.doesNotMatch(reason, /did not report/, reachability);
    assert.ok(reason.includes(externalIp), `${reachability} names ${externalIp}`);
    assert.match(reason, /will not put it in a link/, reachability);
    assert.match(reason, /Public address in Settings/, reachability);
  }

  // Behind carrier-grade NAT or without IPv4 there is no public IP of your own
  // to type in; only a tunnel gets a link.
  for (const reachability of ["cgnat", "noIpv4"]) {
    const reason = linkPendingReason(status(mapped(reachability)), false);
    assert.doesNotMatch(reason, /your public IP/, reachability);
    assert.match(reason, /tunnel/, reachability);
  }

  // Behind a second router the public IP does work, once that router forwards.
  const doubled = linkPendingReason(status(mapped("doubleNat", { externalIp: "192.168.1.2", port: 40123 })), false);
  assert.match(doubled, /your public IP/);
  assert.match(doubled, /40123/);

  // A public mapping still waits for the link rather than inventing a reason.
  assert.match(linkPendingReason(status(mapped("public")), false), /still working out/);
});

test("the open port is the one packs come down, not the one Minecraft uses", () => {
  // Geode maps the pack port and nothing else, so a line about connecting
  // would be read as the game address and handed out as one.
  const line = routerLine(status(mapped("public")), false);
  assert.doesNotMatch(line.detail, /connect at/);
  assert.match(line.detail, /download this server's pack/);
  assert.match(line.detail, /203\.0\.113\.7:25590/);
});

test("every failure and manual setup shows the port to forward by hand", () => {
  const port = 31337;
  const cases = [
    manual({ port }),
    status({ state: "failed", reason: "noGateway" }, { port }),
    status({ state: "failed", reason: "refused" }, { port }),
    status({ state: "failed", reason: "portInUse" }, { port }),
    status({ state: "failed", reason: "permanentOnly" }, { port }),
    status({ state: "failed", reason: "other", detail: "ConflictInMappingEntry" }, { port }),
  ];
  for (const each of cases) {
    const line = routerLine(each, false);
    assert.match(line.detail, /31337/, JSON.stringify(each.mapping));
    assert.notEqual(line.tone, "ok", JSON.stringify(each.mapping));
  }
});

test("a port already in use with automatic setup is not called manual", () => {
  // What the backend reports when the listener could not start: no mapper ran,
  // so the mapping is off even though the admin chose automatic.
  const taken = status({ state: "off" }, { listening: false, listenError: "Address already in use" });
  const router = routerLine(taken, false);
  assert.doesNotMatch(router.title, /manual/i);
  assert.doesNotMatch(router.detail, /Forward TCP port/);
  assert.match(router.title, /not been asked/);

  const pending = linkPendingReason(taken, false);
  assert.doesNotMatch(pending, /manual/i);
  assert.doesNotMatch(pending, /Public address in Settings/);
  assert.match(pending, /not listening on port 25590/);

  // Not a reason to hand out a public address either: it is still not listening.
  assert.doesNotMatch(linkPendingReason(taken, true), /still working out/);
  // A moment before it starts listening is not manual setup either: the router
  // has not been asked, so it has not failed to say anything.
  assert.match(linkPendingReason(status({ state: "off" }, { listening: false }), false), /still working out/);

  // Manual setup that cannot listen says so too, rather than blaming the address.
  assert.match(linkPendingReason(manual({ listening: false, listenError: "Address already in use" }), false), /not listening/);
  assert.match(routerLine(manual({ listening: false }), false).title, /manual/i);
});

test("each failure says what it means", () => {
  const say = (reason, extra = {}) => routerLine(status({ state: "failed", reason, ...extra }), false);
  assert.match(say("noGateway").detail, /UPnP/);
  assert.match(say("refused").title, /refused/i);
  assert.match(say("portInUse").detail, /different port/);
  assert.match(say("permanentOnly").title, /for good/);
  assert.match(say("permanentOnly").detail, /by hand/);
  assert.doesNotMatch(say("permanentOnly").title, /unknown/i);
  assert.match(say("other", { detail: "ConflictInMappingEntry" }).detail, /ConflictInMappingEntry/);
  assert.doesNotMatch(say("other").detail, /undefined/);
});

test("the listener reports its own failure before anything else", () => {
  const broken = listenLine(status({ state: "off" }, { listening: false, listenError: "Address already in use" }));
  assert.equal(broken.tone, "bad");
  assert.match(broken.detail, /Address already in use/);
  assert.equal(listenLine(status({ state: "off" })).tone, "ok");

  // Quoted errors arrive with and without their own full stop.
  const dotted = listenLine(status({ state: "off" }, { listening: false, listenError: "Permission denied." }));
  assert.doesNotMatch(dotted.detail, /\.\./);
  const router = routerLine(status({ state: "failed", reason: "other", detail: "Conflict in mapping entry." }), false);
  assert.doesNotMatch(router.detail, /\.\./);
  assert.equal(listenLine(status({ state: "off" }, { listening: false })).tone, "info");
});

test("a listener with no sandbox says so, and what to do about it", () => {
  const open = listenLine(status({ state: "off" }, { unsandboxed: "Install the package called bubblewrap." }));
  assert.equal(open.tone, "warn");
  assert.match(open.detail, /not in a sandbox.*Install the package called bubblewrap\.$/);
  assert.doesNotMatch(listenLine(status({ state: "off" })).detail, /sandbox/);
});

test("a pack host that fell over is not blamed on the port", () => {
  const listenError = "the part of Geode that answers players stopped unexpectedly";
  const retry = { attempts: 1, nextInSeconds: 4, needsYou: false };
  const line = listenLine(status({ state: "off" }, { listening: false, listenError, retry }));
  assert.equal(line.tone, "warn");
  assert.match(line.detail, /^The part of Geode that answers players stopped unexpectedly\./);
  assert.doesNotMatch(line.title + line.detail, /port/);
  // The words it goes by are the ones Rust says.
  for (const file of ["service", "answers"]) {
    const rust = readFileSync(new URL(`../../src-tauri/src/share/${file}.rs`, import.meta.url), "utf8");
    assert.ok(rust.includes('"the part of Geode that answers players'), file);
  }
});

/** A listener that could not start and is being tried again. */
const retrying = (retry) =>
  status(
    { state: "off" },
    { listening: false, listenError: "Address already in use", retry },
  );

test("a listener still being tried again is not a listener that is broken", () => {
  const trying = listenLine(retrying({ attempts: 2, nextInSeconds: 8, needsYou: false }));
  assert.equal(trying.tone, "warn");
  // "Within", because the number stands still: it is worked out when the
  // status is sent, and the status is only sent once an attempt, so a tab
  // left open reads the same wait for the whole of it.
  assert.match(trying.detail, /trying again within 8 seconds/);
  assert.doesNotMatch(trying.detail, /trying again in 8 seconds/);
  // The attempt named is the one to come, not the ones behind it.
  assert.match(trying.detail, /attempt 3/);
  assert.match(trying.detail, /Address already in use/);

  // A wait of no seconds left reads as a moment rather than "in 0 seconds".
  const imminent = listenLine(retrying({ attempts: 1, nextInSeconds: 1, needsYou: false }));
  assert.match(imminent.detail, /in a moment/);
  assert.doesNotMatch(imminent.detail, /in 1 seconds/);

  // Past the threshold it is the admin's to fix, and says what to do.
  const stuck = listenLine(retrying({ attempts: 5, nextInSeconds: 60, needsYou: true }));
  assert.equal(stuck.tone, "bad");
  assert.match(stuck.detail, /5 attempts/);
  assert.match(stuck.detail, /close the program/);
  assert.match(stuck.detail, /Address already in use/);

  // Changing the port is never the advice that comes first, and never without
  // saying what it costs: every link already sent carries the old one.
  for (const line of [trying, stuck]) {
    assert.match(line.detail, /breaks every link you have already sent/);
    const port = line.detail.indexOf("Changing the port");
    assert.ok(port > line.detail.length / 2, `port advice leads: ${line.detail}`);
  }
  // And it is still said for a failure nobody is retrying.
  assert.match(
    listenLine(status({ state: "off" }, { listening: false, listenError: "Permission denied" })).detail,
    /breaks every link you have already sent/,
  );

  // The missing link follows: late while it tries, and not a dead end.
  assert.match(
    linkPendingReason(retrying({ attempts: 2, nextInSeconds: 8, needsYou: false }), false),
    /trying again/,
  );
  assert.doesNotMatch(
    linkPendingReason(retrying({ attempts: 5, nextInSeconds: 60, needsYou: true }), false),
    /trying again/,
  );
});

test("the router note does not tell the admin to fix what Geode is fixing", () => {
  // The listening note printed directly above says to leave the port alone
  // while Geode tries for it; "fix that first" here answers the same second
  // the other way.
  const trying = retrying({ attempts: 2, nextInSeconds: 8, needsYou: false });
  assert.doesNotMatch(routerLine(trying, false).detail, /fix that first/);
  assert.match(routerLine(trying, false).detail, /as soon as it is listening/);

  // Once nobody expects trying to work, it is the admin's again.
  const stuck = retrying({ attempts: 5, nextInSeconds: 60, needsYou: true });
  assert.match(routerLine(stuck, false).detail, /fix that first/);
  const alone = status({ state: "off" }, { listening: false, listenError: "Address already in use" });
  assert.match(routerLine(alone, false).detail, /fix that first/);
});

test("a firewall that keeps players out is said, and only then", () => {
  // The router shows the port open and every player times out, with nothing
  // else on the page pointing at it.
  const kept = "Windows' firewall keeps players' Geode from reaching this one.";
  const blocked = listenLine(status({ state: "off" }, { firewall: kept }));
  assert.equal(blocked.tone, "bad");
  assert.match(blocked.title, /firewall/);
  assert.ok(blocked.detail.startsWith(kept));

  const listening = listenLine(status({ state: "off" }));
  assert.equal(listening.tone, "ok");
  assert.doesNotMatch(listening.detail, /firewall/);
});

test("a missing link explains what is missing", () => {
  assert.match(linkPendingReason(status({ state: "searching" }), false), /still working out/);
  const byHand = linkPendingReason(manual(), false);
  assert.match(byHand, /did not tell Geode its public address/);
  assert.match(byHand, /Public address in Settings/);
  const failed = linkPendingReason(status({ state: "failed", reason: "noGateway" }), false);
  assert.match(failed, /did not open the port or report an address/);
  assert.match(failed, /forwarded by hand/);
  assert.match(failed, /Public address in Settings/);
  assert.match(linkPendingReason(null, false), /still working out/);
});

test("manual setup shows the address the router reported, and what a link will use", () => {
  const found = manual({ detected: { ip: "203.0.113.7", reachability: "public" } });
  const line = routerLine(found, false);
  assert.match(line.title, /manual/i);
  assert.notEqual(line.tone, "ok");
  assert.match(line.detail, /Forward TCP port 25590/);
  assert.match(line.detail, /203\.0\.113\.7:25590/);
  assert.doesNotMatch(line.detail, /Public address in Settings/);
  // The link comes from it, so there is nothing to explain but the wait.
  assert.match(linkPendingReason(found, false), /still working out/);

  // A public address set in Settings is what links use, not the router's.
  const overridden = routerLine(found, true);
  assert.doesNotMatch(overridden.detail, /links use 203/);
  assert.match(overridden.detail, /public address from Settings/);

  // Nothing learned: say so, and where the address goes instead.
  const unknown = routerLine(manual(), false);
  assert.match(unknown.detail, /did not say what its public address is/);
  assert.match(unknown.detail, /Public address in Settings/);
});

test("manual setup says nothing about the router's answer before it has one", () => {
  // Still asking the first time: not a reason to go and type an address.
  const asking = manual({ asking: true });
  assert.match(routerLine(asking, false).detail, /is asking your router/);
  assert.doesNotMatch(routerLine(asking, false).detail, /did not say|Public address in Settings/);
  assert.match(linkPendingReason(asking, false), /still working out/);

  // Not listening: the router has not been asked at all.
  const idle = manual({ listening: false });
  assert.doesNotMatch(routerLine(idle, false).detail, /did not say|Public address in Settings/);
  assert.match(routerLine(idle, false).detail, /once it is listening/);
  assert.match(linkPendingReason(idle, false), /still working out/);
});

test("every router failure says Geode keeps asking on its own", () => {
  // The mapper retries ten seconds on, at most a minute apart after that, and
  // the page follows. Without saying so, an admin who has just switched UPnP
  // on restarts Geode or changes the port — the one change that breaks links
  // already handed out.
  for (const reason of ["noGateway", "refused", "portInUse", "permanentOnly", "other"]) {
    const line = routerLine(status({ state: "failed", reason, detail: "Conflict" }), false);
    assert.match(line.detail, /keeps asking/, reason);
    assert.match(line.detail, /within a minute/, reason);
  }
});

test("a public address already set is not asked for by a router that refused", () => {
  // Links use the Settings address whatever the router says, so switching to
  // manual detection could not change theirs: it would only ask them to expose
  // a port for nothing.
  for (const [reason, extra] of [["refused", {}], ["permanentOnly", {}], ["other", { detail: "Conflict" }]]) {
    const failed = status({ state: "failed", reason, ...extra });
    assert.match(routerLine(failed, false).detail, /Set it up myself/, reason);
    assert.doesNotMatch(routerLine(failed, true).detail, /Set it up myself/, reason);
    assert.doesNotMatch(routerLine(failed, true).detail, /reads your public address/, reason);
    // Still the failure and still the port to forward, only without the aside.
    assert.match(routerLine(failed, true).detail, /by hand|yourself/, reason);
  }
});

test("a router that answered but would not open the port points at manual setup, which reads its address", () => {
  for (const [reason, extra] of [["refused", {}], ["permanentOnly", {}], ["other", { detail: "Conflict" }]]) {
    const failed = status({ state: "failed", reason, ...extra });
    const detail = routerLine(failed, false).detail;
    assert.match(detail, /Set it up myself/, reason);
    assert.match(linkPendingReason(failed, false), /Set it up myself/, reason);
    // The retry comes before that aside, never after it: manual setup stops
    // the mapper, so a minute read as what follows switching to it would be
    // wrong — detection asks the router again every half hour.
    assert.ok(detail.indexOf("keeps asking") < detail.indexOf("Set it up myself"), reason);
  }
  // No router answered, or the port is someone else's: manual setup would learn nothing more.
  for (const reason of ["noGateway", "portInUse"]) {
    const failed = status({ state: "failed", reason });
    assert.doesNotMatch(routerLine(failed, false).detail, /Set it up myself/, reason);
    assert.doesNotMatch(linkPendingReason(failed, false), /Set it up myself/, reason);
  }
});

test("manual setup behind carrier-grade NAT or a second router says so before anyone forwards anything", () => {
  const shared = manual({ detected: { ip: "100.64.1.2", reachability: "cgnat" } });
  const cgnat = routerLine(shared, false);
  assert.equal(cgnat.tone, "bad");
  assert.match(cgnat.title, /cannot reach/i);
  assert.match(cgnat.detail, /100\.64\.1\.2/);
  assert.doesNotMatch(cgnat.detail, /opened the port/);
  const cgnatReason = linkPendingReason(shared, false);
  assert.match(cgnatReason, /100\.64\.1\.2/);
  assert.doesNotMatch(cgnatReason, /your public IP/);

  const doubled = manual({ port: 31337, detected: { ip: "192.168.1.2", reachability: "doubleNat" } });
  const line = routerLine(doubled, false);
  assert.match(line.title, /another router/i);
  assert.match(line.detail, /31337 on both routers/);
  assert.match(linkPendingReason(doubled, false), /192\.168\.1\.2/);

  assert.equal(routerLine(manual({ detected: { ip: "0.0.0.0", reachability: "noIpv4" } }), false).tone, "bad");
});

/** A shared server whose address players are given, as the read-out sees it. */
const readOutAt = (address) => readOutHint(status(mapped("public"), { address }));

test("an address read out off the default port says the port has to be typed", () => {
  // A player's Geode looks a bare host up on 25590, not on the admin's port.
  for (const address of ["127.0.0.1:38033", "host.playit.gg:12345", "[2001:db8::1]:40000"]) {
    const hint = readOutAt(address);
    assert.match(hint, /port included/, address);
    assert.match(hint, /25590/, address);
  }
  for (const address of ["203.0.113.7:25590", "play.example.com:25590", "[2001:db8::1]:25590"]) {
    const hint = readOutAt(address);
    assert.doesNotMatch(hint, /port included/, address);
    assert.match(hint, /leave the port off/, address);
  }

  // An https:// address has no port to add, but does need its scheme.
  const https = readOutAt("https://pack.example.com");
  assert.match(https, /https:\/\/ included/);
  assert.doesNotMatch(https, /port/);
  // And a link to one is checked no better than typing it, so do not say so.
  assert.doesNotMatch(https, /first connection/);

  // With no address known yet, nothing is claimed about one.
  const none = readOutHint(null);
  assert.match(none, /Join a server/);
  assert.doesNotMatch(none, /port/);
});

test("an address that is never coming is not read out as one on its way", () => {
  // Behind carrier-grade NAT, a second router or with no IPv4 the address
  // stays null for good, so "once Geode knows it" would be a promise nothing
  // can keep. What a player does with the password is still said here, where
  // nothing else says it; where to set an address that works is not, because
  // the notes above and below this block already do.
  for (const reachability of ["cgnat", "doubleNat", "noIpv4"]) {
    const hint = readOutHint(status(mapped(reachability)));
    assert.doesNotMatch(hint, /once Geode knows it/, reachability);
    assert.match(hint, /Join a server/, reachability);
    assert.doesNotMatch(hint, /Public address in Settings/, reachability);
  }
  const detected = readOutHint(manual({ detected: { ip: "100.64.1.2", reachability: "cgnat" } }));
  assert.doesNotMatch(detected, /once Geode knows it/);
  assert.match(detected, /Join a server/);

  // An address still being worked out is still worth waiting for.
  for (const pending of [status({ state: "searching" }), status(mapped("public")), manual()]) {
    assert.match(readOutHint(pending), /once Geode knows it/);
  }
});

test("the address for this network says a link tried from here can fail anyway", () => {
  const here = localAddressHint(
    status(mapped("public"), { address: "203.0.113.7:25590", localAddress: "192.168.1.50:25590" }),
  );
  assert.match(here, /same house or on the same Wi-Fi/);
  // The failure the admin meets first: their own link, from their own machine.
  assert.match(here, /this computer included/);
  assert.match(here, /out to your router and come back in/);
  // And it is the router, not the share, so nobody goes looking at the port.
  assert.match(here, /players elsewhere are unaffected/);

  // Through a domain or tunnel the trip is not the router's to refuse, so the
  // reason names what is actually in the way.
  const tunnelled = localAddressHint(
    status(mapped("public"), { address: "https://pack.example.com", localAddress: "192.168.1.50:25590" }),
  );
  assert.match(tunnelled, /domain or tunnel/);
  assert.doesNotMatch(tunnelled, /your router/);

  // No link to try yet: the address is still what players here use, and
  // nothing is said about trying a link that does not exist.
  for (const pending of [null, status(mapped("cgnat"), { localAddress: "192.168.1.50:25590" })]) {
    const hint = localAddressHint(pending);
    assert.match(hint, /same house or on the same Wi-Fi/);
    assert.doesNotMatch(hint, /can fail/);
  }
});

test("links already sent are called stale only once the address has really moved", () => {
  const at = (address, extra = {}) => status(mapped("public"), { address, ...extra });

  const moved = addressChangedLine(at("198.51.100.4:25590"), "203.0.113.7:25590");
  assert.equal(moved.tone, "warn");
  assert.match(moved.detail, /203\.0\.113\.7:25590/);
  assert.match(moved.detail, /no longer work/);
  // The link above is the answer; the instances players already made are not
  // this note's to promise anything about.
  assert.match(moved.detail, /link above/);
  assert.doesNotMatch(moved.detail, /instance/);

  // The same address, so nothing has gone stale — and taking a link at the
  // address of the day is what puts it here.
  assert.equal(addressChangedLine(at("203.0.113.7:25590"), "203.0.113.7:25590"), null);
  // No link ever taken: nobody has been sent one to go stale.
  assert.equal(addressChangedLine(at("198.51.100.4:25590"), null), null);
  // And with no address known there is no new link to send instead, so the
  // note would be a complaint with no answer to it.
  assert.equal(addressChangedLine(at(null), "203.0.113.7:25590"), null);
  assert.equal(addressChangedLine(null, "203.0.113.7:25590"), null);
});

test("the badge on a server list and the sentence under its link agree", () => {
  const at = (address) => status(mapped("public"), { address });

  // The one case there is a badge for: a link was taken, and the address it
  // was taken at is not the one this computer has now.
  assert.equal(
    linksPointAtOldAddress(at("198.51.100.4:25590"), "203.0.113.7:25590"),
    true,
  );
  // Nothing has moved.
  assert.equal(
    linksPointAtOldAddress(at("203.0.113.7:25590"), "203.0.113.7:25590"),
    false,
  );
  // No link taken — and a server that is not shared reaches this the same way,
  // because the backend names an address only while it is shared.
  assert.equal(linksPointAtOldAddress(at("198.51.100.4:25590"), null), false);
  // No address known, so there is no new link to badge the old one against.
  assert.equal(linksPointAtOldAddress(at(null), "203.0.113.7:25590"), false);
  assert.equal(linksPointAtOldAddress(null, "203.0.113.7:25590"), false);

  // One comparison, so a badge and a sentence can never disagree.
  for (const [address, taken] of [
    ["198.51.100.4:25590", "203.0.113.7:25590"],
    ["203.0.113.7:25590", "203.0.113.7:25590"],
    ["198.51.100.4:25590", null],
    [null, "203.0.113.7:25590"],
  ]) {
    assert.equal(
      linksPointAtOldAddress(at(address), taken),
      addressChangedLine(at(address), taken) !== null,
    );
  }

  // The label the badge carries for a screen reader says which way round it is:
  // the links are old, not the address the Share tab now shows.
  assert.match(OLD_ADDRESS_LABEL, /links you sent/);
  assert.match(OLD_ADDRESS_LABEL, /old address/);
});

// The badge's two halves have different lifetimes: the address Geode can see
// now arrives as an event, while `lastLinkAddress` only ever reaches the
// sidebar and the Servers cards inside the `list_servers` payload the store
// caches. Nothing polls and no event reloads that list, so a Share tab handler
// that changes what the payload would say has to ask for it again — or the
// badge misses the change it exists for and then keeps claiming it after the
// admin has done what it asked. There is no DOM or React renderer under
// `npm test`, so the invariant is checked where it is written.
test("every share change the lists badge also refreshes the server list", async () => {
  const source = await readFile(
    new URL("../views/server/ShareTab.tsx", import.meta.url),
    "utf8",
  );

  // The three calls that change what `list_servers` answers for
  // `lastLinkAddress`: taking a link writes the address, and sharing or
  // stopping decides whether it is reported at all.
  const changesTheList = [
    "api.shareServer(",
    "api.unshareServer(",
    "api.shareLinkCopied(",
  ];

  // Every handler is `async function` at the component's own indentation, and
  // closes with the first `}` back at it.
  const handlers = source.split("\n  async function ").slice(1);
  const covered = [];
  for (const handler of handlers) {
    const name = handler.slice(0, handler.indexOf("("));
    const body = handler.slice(0, handler.indexOf("\n  }"));
    for (const call of changesTheList) {
      if (!body.includes(call)) continue;
      covered.push(call);
      assert.match(
        body,
        /refreshServers\(\)/,
        `${name}() calls ${call}) without refreshing the server list, so the stale-address badge cannot follow it`,
      );
    }
  }
  assert.deepEqual(
    covered.sort(),
    [...changesTheList].sort(),
    "a call that changes what the server list says moved out of a handler, or was renamed",
  );
});

test("first use is the one verification that is not a plain yes", () => {
  for (const typed of [false, true]) {
    assert.equal(verificationLine("pinned", typed).tone, "ok");
    assert.equal(verificationLine("domain", typed).tone, "ok");
    const first = verificationLine("firstUse", typed);
    assert.equal(first.tone, "warn");
    assert.match(first.detail, /link from the server's admin/);
    assert.notEqual(verificationLine("pinned", typed).title, verificationLine("domain", typed).title);
  }
});

test("first use promises only what importing remembers", () => {
  // The fingerprint is remembered by the instance an import makes, not by
  // looking a server up, so "from here on" with no condition would be untrue.
  const first = verificationLine("firstUse", true);
  assert.doesNotMatch(first.title, /from now on/);
  assert.doesNotMatch(first.detail, /from here on/);
  assert.match(first.detail, /Importing remembers it/);
  assert.match(first.detail, /different certificate is refused/);
  // The pin is derived from instances and nothing else, so the memory ends
  // with the last instance joined from that address.
  assert.match(first.detail, /as long as an instance joined from it is still there/);
});

test("a typed address pinned by an earlier join is not credited to a link", () => {
  const remembered = verificationLine("pinned", true);
  assert.doesNotMatch(remembered.title, /link/);
  assert.doesNotMatch(remembered.detail, /in the link/);
  assert.match(remembered.detail, /joined this address before/);

  const linked = verificationLine("pinned", false);
  assert.match(linked.detail, /in the link/);
});

test("a stopped share promises only what sharing again brings back", () => {
  const off = stoppedLine(false);
  assert.equal(off.tone, "info");
  assert.equal(off.title, "Sharing is off");
  // A password replaced while stopped is not the one in links already sent, so
  // those are not promised to work again: only links carrying the one it has.
  assert.doesNotMatch(off.detail, /links you already sent/);
  assert.match(off.detail, /links you sent with it work again/);
  assert.doesNotMatch(off.detail, /config/);

  // A config folder that was being sent goes again, and the admin is told
  // before sharing again rather than after.
  assert.match(stoppedLine(true).detail, /also sends the config folder/);
});

test("the admin is told plainly that a mod rule is a rule and not a wall", () => {
  const hint = forbiddenRuleHint();
  // What it does: off, never deleted, and again on every update.
  assert.match(hint, /turned off, never deleted/);
  assert.match(hint, /every time this server's pack updates/);
  // What it is not. This is the half an admin would be hurt by not reading, so
  // it must name the three ways round it and whose job real enforcement is.
  assert.match(hint, /no anti-cheat/);
  assert.match(hint, /patched Geode, another launcher, or a jar added after an update/);
  assert.match(hint, /your server software's job/);
  // And no word that would read as a guarantee.
  assert.doesNotMatch(hint, /\b(prevents|blocks|stops players|cannot run|enforced)\b/);
});

test("the player is told their mod is off and still theirs, and that turning it back on does not last", () => {
  const hint = forbiddenPlayerHint();
  assert.match(hint, /never deletes them/);
  assert.match(hint, /stays in your mods folder/);
  assert.match(hint, /the server's reason/);
  // The one thing they would otherwise learn by trying it.
  assert.match(hint, /does not last/);
});

test("a rule naming only a mod id carries no site, which is the only pair the backend takes", () => {
  // What the fields hold when the admin typed the mod id the tab's own
  // placeholder suggests and left the project id blank. The site select is
  // never empty, so the site has to come off here — `Forbidden::checked`
  // refuses a site with no project id beside it, which would make the mod id
  // field, the only way to name a jar somebody dropped in by hand, unusable.
  assert.deepEqual(
    forbiddenAsTyped({
      provider: "modrinth",
      projectId: "",
      modId: "xaerominimap",
      reason: "no x-ray on this server",
    }),
    { provider: "", projectId: "", modId: "xaerominimap", reason: "no x-ray on this server" },
  );
  // A project id keeps the site it was typed under: it means nothing without
  // one, and that pair is refused too.
  assert.deepEqual(
    forbiddenAsTyped({ provider: "curseforge", projectId: "238222", modId: "", reason: "no jei" }),
    { provider: "curseforge", projectId: "238222", modId: "", reason: "no jei" },
  );
  // And whitespace is not a project id for a site to belong to.
  assert.equal(
    forbiddenAsTyped({ provider: "modrinth", projectId: "   ", modId: "jei", reason: "no" })
      .provider,
    "",
  );
});

test("a rule says which kind of name it was given, because the two match differently", () => {
  assert.equal(
    forbiddenLabel({ provider: "", projectId: "", modId: "xaerominimap", reason: "no" }),
    "mod id xaerominimap",
  );
  assert.equal(
    forbiddenLabel({ provider: "modrinth", projectId: "AANobbMI", modId: "", reason: "no" }),
    "Modrinth project AANobbMI",
  );
  assert.equal(
    forbiddenLabel({ provider: "curseforge", projectId: "238222", modId: "jei", reason: "no" }),
    "mod id jei, CurseForge project 238222",
  );
});

test("a password replaced while sharing is stopped is not sent before sharing again", () => {
  assert.equal(replacedPasswordBody(true), "Send players the new link or password.");
  // The new link reaches nothing until the server is shared again.
  assert.match(replacedPasswordBody(false), /^Share the server again, then send players the new link or password\.$/);
});

// ---------------------------------------------------------------------------
// Pack links
// ---------------------------------------------------------------------------

function report(over = {}) {
  return {
    referenced: 0,
    embeddedUnknown: 0,
    embeddedElsewhere: 0,
    embeddedTurnedOff: 0,
    embeddedBlocked: 0,
    embeddedDuplicate: 0,
    unnameable: [],
    trouble: [],
    author: null,
    ...over,
  };
}

test("linkKind tells the kinds of link apart and refuses anything else", () => {
  assert.equal(linkKind("geode://join?addr=203.0.113.7:25590&code=7K2QF9XWMP"), "join");
  assert.equal(linkKind("geode://pack?url=https://files.example.com/a.geodepack&h=" + "ab".repeat(32)), "pack");
  assert.equal(linkKind("geode://manage?addr=192.168.1.20:25591&pin=07&code=09"), "manage");
  // Case and one trailing slash are the only forgiveness, the same as the
  // parser in Rust.
  assert.equal(linkKind("GEODE://PACK?url=https://files.example.com/a.geodepack"), "pack");
  assert.equal(linkKind("geode://pack/?url=https://files.example.com/a.geodepack"), "pack");
  assert.equal(linkKind("  geode://pack?url=https://files.example.com/a.geodepack  "), "pack");
  for (const junk of [
    "geode://packs?url=https://files.example.com/a.geodepack",
    "geode://",
    "https://pack.example.com",
    "",
    "geode://@pack?url=https://files.example.com/a.geodepack",
  ]) {
    assert.equal(linkKind(junk), null, junk);
  }
});

test("the same pack link twice opens one dialog", () => {
  const first = nextPack(null, "geode://pack?url=https://files.example.com/a.geodepack&h=1", 1);
  assert.equal(nextPack(first, "geode://pack?url=https://files.example.com/a.geodepack&h=1", 2), first);
  const second = nextPack(first, "geode://pack?url=https://files.example.com/b.geodepack&h=2", 2);
  assert.notEqual(second, first);
  assert.equal(second.seq, 2);
});

test("packStep walks look, download, import, done and offers import once", () => {
  const view = { host: "files.example.com", hash: "ab".repeat(32) };
  const arrival = { stage: "s", preview: { name: "Survival" } };
  const instance = { id: "i", name: "Survival" };
  assert.equal(packStep(null, null, null), "look");
  assert.equal(packStep(view, null, null), "download");
  assert.equal(packStep(view, arrival, null), "import");
  assert.equal(packStep(view, arrival, instance), "done");
  // Once an instance exists there is nothing to offer, whatever else is in
  // hand: importing again would make a second one.
  assert.equal(packStep(null, null, instance), "done");
});

test("the arrival line names the host parsing proved, not one the link claimed", () => {
  assert.match(
    arrivalLine({ host: "files.example.com", hash: "" }).title,
    /files\.example\.com/,
  );
});

test("the public-link check reads as a confirmation or as a warning", () => {
  assert.equal(publicLinkLine("served").tone, "ok");
  assert.match(publicLinkLine("served").title, /serves the pack/);
  assert.equal(publicLinkLine("webPage").tone, "warn");
  // Named exactly as the two controls are labelled — "New instance" in the
  // sidebar and on Library, "Import modpack" inside it. This line used to
  // send somebody to an "Add instance → Import a pack" that has never
  // existed under either name, and the test pinned the wrong one.
  assert.match(publicLinkLine("webPage").detail, /New instance → Import modpack/);
  // A browser follows where Geode will not, so trying the link by hand - what
  // "unknown" says to do - would tell the sharer it works.
  assert.equal(publicLinkLine("redirected").tone, "warn");
  assert.match(publicLinkLine("redirected").detail, /Geode will not/);
  assert.equal(publicLinkLine("unknown").tone, "info");
});

function described(
  listing,
  mcVersion = "1.21.1",
  configFiles = 0,
  configKept = false,
  configPushed = false,
) {
  return {
    name: "Survival",
    mcVersion,
    loader: "fabric",
    loaderVersion: "0.16.9",
    mods: 4,
    serverMods: 0,
    serverKind: "fabric",
    configFiles,
    configKept,
    configPushed,
    revision: "r1",
    serverId: "survival",
    listing,
  };
}

function shareView(extra = {}) {
  return {
    code: "GEODE-ABCDE-FGHJK",
    link: null,
    includeConfig: false,
    shared: true,
    unsupported: null,
    listing: null,
    suggested: { name: "Survival", address: null },
    packAddress: null,
    ...extra,
  };
}

test("a player is told what importing adds to their server list, and only when there is one", () => {
  const line = listingLine(described({ name: "Survival Club", address: "play.example.com:25566" }));
  assert.equal(line.tone, "info");
  assert.match(line.title, /Survival Club/);
  assert.match(line.detail, /play\.example\.com:25566/);
  // Their own servers are not touched, and the game rewrites the list when it
  // closes — both things a player needs before pressing Import, not after.
  assert.match(line.detail, /own servers are left alone/);
  assert.match(line.detail, /Close Minecraft first/);

  assert.match(line.detail, /Multiplayer screen/);

  // A server on a Geode too old to send one, or an admin who set none, says
  // nothing at all rather than promising something that will not happen.
  assert.equal(listingLine(described(null)), null);
  assert.equal(listingLine(described(undefined)), null);
});

test("the admin is told which address is the pack's and which one players play on", () => {
  // Saved: both named, and what happens when it changes.
  const saved = gameAddressHint(
    shareView({
      packAddress: "203.0.113.7:25590",
      listing: { name: "Survival Club", address: "play.example.com:25566" },
    }),
  );
  assert.match(saved, /203\.0\.113\.7:25590/);
  assert.match(saved, /Geode's port/);
  assert.match(saved, /play\.example\.com:25566/);
  assert.match(saved, /nothing downloaded/);

  // Suggested but not saved: the admin is asked to check it, because a
  // forwarded port is something only they know.
  const suggested = gameAddressHint(
    shareView({
      packAddress: "203.0.113.7:25590",
      suggested: { name: "Survival", address: "203.0.113.7:25566" },
    }),
  );
  assert.match(suggested, /check it is the one you forwarded/);

  // Nothing to suggest — an https tunnel, or no public address at all — so
  // the admin is asked rather than given a guess.
  const asked = gameAddressHint(shareView({ packAddress: "https://pack.example.com" }));
  assert.match(asked, /cannot work out the game address/);
  assert.match(asked, /Add Server/);
  // The only branch with no address to hang it on is also the only one whose
  // admin has been given no help, so it is the one that has to say what makes
  // an address answer at all. The other two carry it on their own wording.
  assert.match(asked, /forward that port or point a tunnel at it/);
  // And with no pack address either, the sentence still stands on its own.
  const nothing = gameAddressHint(shareView());
  assert.match(nothing, /Geode's own port/);
  assert.match(nothing, /cannot work out the game address/);
});

test("a player is told the server sends settings files, and what happens to them", () => {
  // The count sits beside Mods, so it has to read as an answer either way.
  assert.equal(settingsFact(described(null, "1.21.1", 14)), "14 files");
  assert.equal(settingsFact(described(null, "1.21.1", 1)), "1 file");
  assert.equal(settingsFact(described(null, "1.21.1", 0)), "None");

  const line = settingsLine(described(null, "1.21.1", 14));
  assert.equal(line.tone, "info");
  assert.match(line.title, /14 settings files/);
  // Both halves of today's truth: theirs to change, and replaced on every
  // update. The second is the one that costs an afternoon if nobody says it.
  assert.match(line.detail, /change them afterwards/);
  assert.match(line.detail, /replaces them again each time it updates/);

  const one = settingsLine(described(null, "1.21.1", 1));
  assert.match(one.title, /1 settings file\b/);
  assert.doesNotMatch(one.title, /files/);

  // A server that sends none says nothing at all rather than reassuring a
  // player about a folder that is not coming.
  assert.equal(settingsLine(described(null, "1.21.1", 0)), null);
});

test("a server too old to say whether it sends settings files is not read as sending none", () => {
  // Rust hands over null for a description without the field. Read as none,
  // the dialog would promise a player something nobody said — and the import,
  // which refuses a pack that breaks that promise, holds this one to nothing.
  const unsaid = described(null, "1.21.1", null);
  assert.equal(settingsFact(unsaid), "Not said");
  const line = settingsLine(unsaid);
  assert.match(line.title, /did not say/);
  assert.match(line.detail, /too old to tell you/);
  assert.match(line.detail, /arrive in place of yours/);
});

test("a server that lets players keep their settings is not described as replacing them", () => {
  const kept = settingsLine(described(null, "1.21.1", 14, true));
  // The whole point of the admin's choice: the sentence that cost a player an
  // afternoon is not said about a server that does not do it.
  assert.doesNotMatch(kept.detail, /replaces them again each time it updates/);
  assert.match(kept.detail, /yours from then on/);
  assert.match(kept.detail, /sends them once/);
  // And the bool covers Send once, whose whole definition is that nothing the
  // admin changes later arrives — so the sentence must not promise a player
  // settings that will never come.
  assert.match(kept.detail, /nothing the admin changes later replaces them/);
  assert.doesNotMatch(kept.detail, /deliberately/);

  // And still said, in full, about one that does.
  const replaced = settingsLine(described(null, "1.21.1", 14, false));
  assert.match(replaced.detail, /replaces them again each time it updates/);
  assert.doesNotMatch(replaced.detail, /yours from then on/);

  // The count itself is the same fact either way.
  assert.equal(settingsFact(described(null, "1.21.1", 14, true)), "14 files");
});

test("a server that pushes settings afterwards is described as doing that", () => {
  const pushed = settingsLine(described(null, "1.21.1", 14, true, true));
  // Theirs to keep, like Send once — and the part Send once cannot promise:
  // the admin's later change arrives, as that setting and nothing else.
  assert.match(pushed.detail, /yours from then on/);
  assert.match(pushed.detail, /stays tuned/);
  assert.match(pushed.detail, /nothing else in the file/);
  assert.match(pushed.detail, /change it straight back/);
  // And neither of the two sentences that are untrue of it: their work is not
  // replaced, and the admin's later changes do reach them.
  assert.doesNotMatch(pushed.detail, /replaces them again each time it updates/);
  assert.doesNotMatch(pushed.detail, /nothing the admin changes later replaces them/);
});

test("the behaviours offered for the config folder say who ends up with what", () => {
  assert.deepEqual(
    configChoices.map((choice) => choice.policy),
    ["ship-once", "merge", "enforce"],
    "gentlest first",
  );
  const detail = (policy) =>
    configChoices.find((choice) => choice.policy === policy).detail;

  // Each one has to say the thing an admin would otherwise find out from their
  // players: that nothing later reaches them, or that their work is lost.
  assert.match(detail("ship-once"), /never again/);
  assert.match(detail("ship-once"), /nothing you change later reaches them/);
  assert.match(detail("enforce"), /each time they press Play/);
  assert.match(detail("enforce"), /is lost/);

  // Keep in sync is the one with something for the admin to do, so it says so
  // — an admin who edits a file and waits for it to travel by itself will
  // think sharing is broken — and it says which files Geode can do it for,
  // because a file it cannot read setting by setting is sent once instead.
  assert.match(detail("merge"), /press Review/);
  assert.match(detail("merge"), /everything else they had tuned stays tuned/);
  // Which files it can do it for, named by what they are rather than by
  // "most of them": an admin whose file is not one of these needs to know
  // before they pick, not from Review afterwards.
  assert.match(detail("merge"), /\.properties/);
  assert.match(detail("merge"), /\.toml/);
  assert.match(detail("merge"), /\.json/);
  assert.match(detail("merge"), /sent once instead/);

  // Named for what happens, not for the word the code uses.
  assert.deepEqual(
    configChoices.map((choice) => choice.label),
    ["Send once", "Keep in sync", "Always replace"],
  );
});

test("the admin is told when a config change reaches players, per behaviour", () => {
  // Always the same promise about mods; the config half is the admin's choice.
  for (const policy of [null, "ship-once", "merge", "enforce"]) {
    assert.match(whenPlayersGetChanges(policy), /changes to mods and client mods/);
    assert.match(whenPlayersGetChanges(policy), /keep Geode open/);
  }

  // A folder nobody is sent is not mentioned at all.
  assert.doesNotMatch(whenPlayersGetChanges(null), /config folder/);

  assert.match(whenPlayersGetChanges("enforce"), /replacing their copies/);
  // The mistake this sentence exists to stop: an admin editing a config file
  // under Send once and waiting for it to travel.
  assert.match(whenPlayersGetChanges("ship-once"), /does not/);
  assert.match(whenPlayersGetChanges("ship-once"), /theirs now/);
  // And the same mistake under Keep in sync, where the remedy is different:
  // the file does not travel, the settings the admin sends do.
  assert.match(whenPlayersGetChanges("merge"), /players keep their own/);
  assert.match(whenPlayersGetChanges("merge"), /the settings you send below/);
});

test("the picker says what picking files is for and what it costs", () => {
  // Why there is a picker at all: a real config folder collects things that
  // are not settings, and sending the folder whole cannot say no to any of
  // them.
  assert.match(pickingSettingsHint(), /not settings/);
  assert.match(pickingSettingsHint(), /window layouts/);
  // And the one drawback of an allowlist, said rather than found out from a
  // player whose mod has the wrong settings.
  assert.match(pickingSettingsHint(), /will not travel until you pick it/);

  // Nothing picked is a behaviour and not an absence of one: an admin who
  // read it as "nothing travels" would turn a working share off.
  assert.match(wholeConfigHint(), /Every file in the config folder travels/);
  assert.match(wholeConfigHint(), /ones a mod writes later/);

  // The one thing the listing cannot show, because there is no row for a file
  // nobody has put there yet.
  assert.match(clientFilesHint(), /not on a server's disk/);
  assert.match(clientFilesHint(), /client-files/);
  assert.match(clientFilesHint(), /top of each player's game folder/);
});

test("a settings row says what it will do, where it lands, and what it cannot do", () => {
  const row = (over) => ({
    path: "config/sodium.properties",
    lands: "config/sodium.properties",
    size: 17,
    sent: true,
    policy: "merge",
    canSync: true,
    ...over,
  });

  // Each behaviour read as what happens to the player's copy.
  assert.match(settingsRowNote(row({ policy: "ship-once" })), /Sent once, then theirs/);
  assert.match(settingsRowNote(row({})), /plus the settings you send/);
  assert.match(settingsRowNote(row({ policy: "enforce" })), /Replaced every time they press Play/);

  // Where it lands, only when that is not where it sits — which is the one
  // case an admin cannot work out: the path they picked is not the path the
  // player gets.
  assert.doesNotMatch(settingsRowNote(row({})), /Players get it as/);
  const client = settingsRowNote(
    row({ path: "client-files/options.txt", lands: "options.txt", policy: "ship-once" }),
  );
  assert.match(client, /Players get it as options\.txt/);

  // A file no setting can be found inside says so on its own row, rather than
  // sitting under a label reading "only the settings I change" and quietly
  // doing something else.
  const opaque = settingsRowNote(row({ policy: "ship-once", canSync: false }));
  assert.match(opaque, /cannot read this one setting at a time/);
  assert.match(opaque, /cannot be kept in sync/);
  // Which rules out the one behaviour and not the other: such a file can still
  // be replaced every time, and a row that says so must not also say it is
  // only ever sent once.
  const replaced = settingsRowNote(row({ policy: "enforce", canSync: false }));
  assert.match(replaced, /Replaced every time they press Play/);
  assert.doesNotMatch(replaced, /sent once/i);
  assert.doesNotMatch(settingsRowNote(row({})), /cannot read this/);
});

test("a pick that will never travel is a reason on its row, not a disappearance", () => {
  // The path, then the reason, ended as a sentence however it arrived: a row
  // that silently did nothing is how an admin concludes sharing is broken.
  assert.equal(
    refusedSettingLine({ path: "config/a.toml", why: "There is no such file on this server any more." }),
    "config/a.toml — There is no such file on this server any more.",
  );
  assert.equal(
    refusedSettingLine({ path: "ops.json", why: "Not a settings file" }),
    "ops.json — Not a settings file.",
  );
});

test("the admin is told that a push is deliberate and cannot be recalled", () => {
  // Both halves, because each is a mistake an admin makes exactly once: an
  // edit nobody sent reaches nobody, and a push cannot be taken back.
  assert.match(pushingHint(), /reach nobody until you send them/);
  assert.match(pushingHint(), /next time they press Play/);
  assert.match(pushingHint(), /no undo/);
  assert.match(pushingHint(), /change the setting again/);

  // A Review that found nothing names the reason an admin is most likely to
  // be looking at it, rather than leaving an empty screen to be read as a
  // broken feature.
  assert.match(nothingToPushHint(), /changed and then changed back/);
  assert.match(nothingToPushHint(), /compares the settings rather than the file/);
  assert.match(nothingToPushHint(), /send it again/);
});

test("a setting on the review screen reads as what it was and what it becomes", () => {
  const moved = (was, now) => ({ path: "config/a.properties", key: ["fov"], was, now });
  assert.match(movedSetting(moved("70", "90")), /fov — 70 becomes 90/);
  // A setting that is new since the last push: nobody has been sent it.
  assert.match(movedSetting(moved(null, "90")), /new setting, 90/);
  // And the one change that cannot be undone by changing a value back, said
  // as a removal rather than left to be inferred from an empty value.
  assert.match(movedSetting(moved("70", null)), /remove this setting from players' files/);
  assert.match(movedSetting(moved("70", null)), /you had 70/);
  // A nested setting is named by its parts rather than by a dotted string,
  // because a real table name can hold dots of its own.
  assert.match(
    movedSetting({ path: "config/a.toml", key: ["general", "fov"], was: "70", now: "90" }),
    /general → fov/,
  );
});

test("a player is told what the server changed, and only interrupted by their own", () => {
  const sync = (yours, rest, skipped = []) => ({
    at: 4,
    when: 0,
    yours,
    rest,
    skipped,
  });
  const mine = {
    path: "config/sodium.properties",
    key: ["renderDistance"],
    had: "24",
    now: "12",
  };

  // The promise is in every one of these, because it is the only reason a
  // player should be relaxed about any of it.
  const both = lastSyncLine(sync([mine], 7));
  assert.equal(both.tone, "info");
  assert.match(both.title, /changed 8 settings/);
  assert.match(both.detail, /Nothing else in these files was changed/);
  assert.match(both.detail, /And 7 you had not changed/);

  // Nothing of theirs moved: a count, and no row to read.
  const theirs = lastSyncLine(sync([], 1));
  assert.match(theirs.title, /changed 1 setting\b/);
  assert.match(theirs.detail, /It was a setting you had not changed/);

  // A file that could not be written is a warning, and names itself.
  const skipped = lastSyncLine(sync([], 1, ["config/a.properties — this file is read-only"]));
  assert.equal(skipped.tone, "warn");
  assert.match(skipped.detail, /could not be written/);
  assert.match(skipped.detail, /read-only/);

  // And an update where nothing landed at all changed nothing: a heading
  // reading "changed 0 settings" is a count, which is read and believed, so
  // the panel says what could not be written instead.
  const none = lastSyncLine(sync([], 0, ["config/a.properties — this is not an ordinary file"]));
  assert.equal(none.tone, "warn");
  assert.doesNotMatch(none.title, /0 settings/);
  assert.match(none.title, /A settings file could not be written/);
  assert.match(none.detail, /Nothing in them was changed/);
  assert.match(none.detail, /not an ordinary file/);
  assert.match(
    lastSyncLine(sync([], 0, ["config/a.properties", "config/b.properties"])).title,
    /2 settings files could not be written/,
  );

  // The row carries their own value, because that is where they decide
  // whether to put it back and a value tuned weeks ago is not remembered.
  assert.match(yourSetting(mine), /config\/sodium\.properties/);
  assert.match(yourSetting(mine), /the server set 12 \(you had 24\)/);
  assert.match(
    yourSetting({ ...mine, had: null }),
    /you had no such setting/,
  );
  assert.match(
    yourSetting({ ...mine, now: null }),
    /the server removed it \(you had 24\)/,
  );
});

test("the switch that stops a server's settings says what turning it off costs", () => {
  // Off: the cost is named, because a mod refusing to let them join is not
  // something a player would guess at — and so is the thing that makes it
  // safe to flip back.
  assert.match(serverSettingsHint(true), /including files it would otherwise replace/);
  assert.match(serverSettingsHint(true), /will not let you join/);
  assert.match(serverSettingsHint(true), /arrives at once/);
  assert.doesNotMatch(serverSettingsHint(true), /deleted/);

  // On: what it actually does, including that a later change arrives as the
  // one setting rather than as the whole file.
  assert.match(serverSettingsHint(false), /yours to change/);
  assert.match(serverSettingsHint(false), /nothing else in the file/);
});

// ---------------------------------------------------------------------------
// The export dialog
// ---------------------------------------------------------------------------

const account = (username, active) => ({
  id: username,
  username,
  kind: "microsoft",
  active,
  needsReauth: false,
  sourceLabel: null,
});

test("authorDefault credits the signed-in account and invents nobody", () => {
  assert.equal(
    authorDefault([account("Someone", false), account("Notch", true)]),
    "Notch",
  );

  // Nobody signed in: empty, so the backend writes the "Anonymous" a reader
  // shows rather than anything here guessing a name that travels in the file.
  assert.equal(authorDefault([account("Someone", false)]), "");
  assert.equal(authorDefault([]), "");
});

// The author box is the one thing in a pack that is about the sharer rather
// than the instance, and the name in it travels inside the file. There is no
// DOM or React renderer under `npm test`, so the invariant is checked where it
// is written.
test("an emptied author box credits nobody, not the account it was filled from", async () => {
  const source = await readFile(new URL("../components/ExportModal.tsx", import.meta.url), "utf8");
  const call = source.slice(source.indexOf("api.exportCurseforgePack("));
  // To the end of the call, not the first `)` — `author.trim()` has one of its
  // own.
  const args = call.slice(0, call.indexOf(");"));

  // `null` is the backend's "nobody answered", which it stands the signed-in
  // account's name in for. Sending it for a box the sharer emptied writes
  // their real account name into the pack under a placeholder promising
  // "Anonymous" — and the toast then credits them by name.
  assert.match(args, /author\.trim\(\)/);
  assert.doesNotMatch(args, /null/);
});

test("groupNote says bytes, and names the format refusing to link, from what the backend answered", () => {
  // A shader pack in a CurseForge pack: the format names two integers and no
  // folder, so only mods can be linked. It says which format, because that is
  // the thing the sharer can act on.
  const refused = groupNote("curseforge", "shaderPacks", false, true);
  assert.match(refused, /bundled in as bytes/i);
  assert.match(refused, /a CurseForge pack/);
  assert.match(refused, /only link mods/);

  // The same group in a format that can link it says so instead — and names
  // the platform whose copy it can link, because that is what decides whether
  // a given file travels as a link. A .mrpack carries a Modrinth index and
  // nothing else; a CurseForge manifest names CurseForge ids. "A platform"
  // promised a link for a mod only the other one has, which the summary
  // immediately below then counted as bundled in.
  assert.match(groupNote("mrpack", "shaderPacks", true, true), /Linked where Modrinth has/);
  assert.match(groupNote("curseforge", "mods", true, true), /Linked where CurseForge has/);
  assert.doesNotMatch(groupNote("curseforge", "mods", true, true), /a platform/);
  // A .geodepack's notes name any platform Geode can ask, so there it is true.
  assert.match(groupNote("geodepack", "mods", true, true), /Linked where a platform has/);

  // Nothing names a world, so no format is blamed for not linking one — and
  // the row says nothing at all, because that answer is the same for all four
  // of `UNNAMEABLE_GROUPS` in every format and the dialog states it once above
  // the list. The claim did not go; it moved to where it is now made.
  assert.equal(groupNote("geodepack", "saves", false, true), null);
  assert.ok(UNNAMEABLE_GROUPS.includes("saves"));
  assert.match(UNNAMEABLE_NOTE, /No platform names a file like this/);
  assert.doesNotMatch(UNNAMEABLE_NOTE, /geodepack/);

  // A Prism instance zip is the one format where a link is not an alternative
  // to the bytes, so it must not promise a smaller download.
  const prism = groupNote("prism", "mods", true, false);
  assert.match(prism, /travel inside the zip either way/);
  assert.doesNotMatch(prism, /Linked where/);
});

const journey = (fileName, why) => ({
  kind: "mod",
  fileName,
  disabled: false,
  size: 1,
  travels: why ? "copied" : "linked",
  provider: why ? null : "modrinth",
  why: why ?? null,
});

test("copiedByReason keeps one list per reason, in a fixed order, and leaves out the rest", () => {
  const listed = copiedByReason([
    journey("linked.jar", null),
    journey("dupe.jar", "duplicate"),
    journey("secret.jar", "unknown"),
    journey("off.jar", "turnedOff"),
    journey("other.jar", "unknown"),
  ]);

  // Declared order, not the order the files happened to arrive in: the list
  // must not reshuffle itself when a mod is added.
  assert.deepEqual(
    listed.map((group) => group.why),
    ["unknown", "turnedOff", "duplicate"],
  );
  assert.deepEqual(
    listed[0].files.map((file) => file.fileName),
    ["secret.jar", "other.jar"],
  );
  // A file that travels as a link is in no reason's list.
  assert.ok(!listed.some((group) => group.files.some((file) => file.fileName === "linked.jar")));
  assert.deepEqual(copiedByReason([journey("linked.jar", null)]), []);
});

test("a joined instance says where its link goes, as Rust writes an address", () => {
  const to = (address) => linkAddress({ address, code: "c" });
  assert.equal(to({ kind: "direct", host: "192.168.1.5", port: 25590 }), "192.168.1.5:25590");
  // An IPv6 address is full of colons, so the brackets keep the port apart.
  assert.equal(to({ kind: "direct", host: "fd00::5", port: 25590 }), "[fd00::5]:25590");
  assert.equal(to({ kind: "https", url: "https://pack.example.org" }), "https://pack.example.org");
  // On the page itself and in its Settings, or a link that broke is only found by a toast.
  for (const file of ["../views/InstanceView.tsx", "../views/instance/SettingsTab.tsx"]) {
    const source = readFileSync(new URL(file, import.meta.url), "utf8");
    assert.match(source, /linkAddress\(instance\.joined\)/, file);
    assert.match(source, /<ServerLinkModal/, file);
  }
});

test("exportSummary never tells a Prism recipient to download anything", () => {
  const prism = exportSummary("prism", report({ referenced: 12 }));
  assert.match(prism, /All 12 named/);
  assert.match(prism, /check every one for updates/);
  assert.match(prism, /Every jar travels inside the zip/);
  assert.doesNotMatch(prism, /linked for the recipient to download/);

  // Every other format counts what the recipient fetches instead.
  assert.match(
    exportSummary("mrpack", report({ referenced: 12 })),
    /All 12 linked for the recipient to download/,
  );
});

test("the export dialog's summary does not restate the headings under it", () => {
  // The dialog prints a heading per reason — "Could not be linked — 2" — with
  // the file names beneath it, so the summary saying the same reason and the
  // same number two lines above was saying it twice. The toast has no such
  // list, which is why it keeps them and why the default is on.
  const report_ = report({ referenced: 3, embeddedElsewhere: 2, embeddedUnknown: 1 });
  const toast = exportSummary("curseforge", report_);
  const dialog = exportSummary("curseforge", report_, false);

  assert.match(toast, /bundled in because a CurseForge pack cannot link/);
  assert.match(toast, /bundled in because nothing Geode asked has them/);
  assert.doesNotMatch(dialog, /bundled in because/);

  // Both still say how many went each way: a summary that made the reader add
  // the headings up would be a worse summary, not a shorter one.
  assert.match(dialog, /3 linked for the recipient to download, 3 bundled in/);

  // And neither drops what is about this export rather than about a reason.
  for (const said of [toast, dialog]) {
    assert.match(said, /Only mods can be linked in this format/);
  }
});

test("exportSummary blames the format that could not link, by name", () => {
  const said = exportSummary("curseforge", report({ referenced: 3, embeddedElsewhere: 2 }));
  assert.match(said, /3 linked for the recipient to download/);
  assert.match(said, /2 bundled in because a CurseForge pack cannot link to where they came from/);
  // The author is the one thing in a pack about the sharer, and it travels.
  assert.match(exportSummary("curseforge", report({ author: "Notch" })), /Credited to Notch/);
});
