#!/usr/bin/env node
//
// Sign a release, on the owner's own PC.
//
// The private key exists there and nowhere else. GitHub builds the files and
// cannot sign them, so somebody who got into the GitHub account could not send
// an update to anybody who already has Geode: an installed Geode refuses
// whatever this key did not sign.
//
// Run it once per release, after the release workflow has finished and before
// the draft is published. It never publishes anything.
//
//   node scripts/sign-release.mjs v0.2.0
//
// The key is ~/.tauri/geode.key, or whatever TAURI_SIGNING_PRIVATE_KEY_PATH
// names. docs/releasing.md has the steps around this one.

import { spawnSync } from "node:child_process";
import { createHash, createPublicKey, verify } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";

const root = join(import.meta.dirname, "..");
const tauri = join(root, "node_modules/.bin/tauri");
const keyPath = process.env.TAURI_SIGNING_PRIVATE_KEY_PATH || join(homedir(), ".tauri/geode.key");

const { productName, plugins } = JSON.parse(
  readFileSync(join(root, "src-tauri/tauri.conf.json"), "utf8"),
);
// The repository an installed Geode looks for updates in is the one to sign for.
const repo = plugins.updater.endpoints[0].match(/^https:\/\/github\.com\/([^/]+\/[^/]+)\//)[1];

function stop(why) {
  console.error(why);
  process.exit(1);
}

function gh(...args) {
  const ran = spawnSync("gh", args, { encoding: "utf8", maxBuffer: 1 << 26 });
  if (ran.error) stop("This needs `gh`, GitHub's own command line tool, and it is not installed.");
  if (ran.status !== 0) stop(`GitHub did not answer \`gh ${args.join(" ")}\`:\n${ran.stderr.trim()}`);
  return ran.stdout;
}

/** Ask in the terminal. `hidden` is for the password, which is not echoed. */
function ask(question, hidden = false) {
  const read = `IFS= read -r${hidden ? "s" : ""}p "$1" answer; printf %s "$answer"`;
  const { stdout } = spawnSync("bash", ["-c", read, "ask", question], {
    encoding: "utf8",
    stdio: ["inherit", "pipe", "inherit"],
  });
  if (hidden) console.log();
  return stdout;
}

/** Base64, read as strictly as the updater reads it. */
function decode(text) {
  const bytes = Buffer.from(text.trim(), "base64");
  if (bytes.toString("base64") !== text.trim()) throw new Error("not base64");
  return bytes;
}

/**
 * Whether an installed Geode would take this file as this version: the checks
 * `tauri-plugin-updater` makes, in its order. The signature covers the file, a
 * second one covers the comment beside it, and the version is in that comment,
 * which is where `requireSignedVersion` reads it.
 */
function accepted(bytes, signature, publicKey, version) {
  try {
    const key = decode(decode(publicKey).toString().split("\n")[1]);
    const [, line, comment, global] = decode(signature).toString().split("\n");
    const signed = decode(line);
    const trusted = comment.slice("trusted comment: ".length);
    const ed25519 = createPublicKey({
      key: { kty: "OKP", crv: "Ed25519", x: key.subarray(10).toString("base64url") },
      format: "jwk",
    });
    return (
      // Two bytes of algorithm, eight that name the key, then the signature.
      signed.subarray(2, 10).equals(key.subarray(2, 10)) &&
      verify(null, createHash("blake2b512").update(bytes).digest(), ed25519, signed.subarray(10)) &&
      verify(null, Buffer.concat([signed.subarray(10), Buffer.from(trusted)]), ed25519, decode(global)) &&
      trusted.split("\t").includes(`version:${version}`)
    );
  } catch {
    return false;
  }
}

const tag = process.argv[2] ?? "";
if (!/^v\d+\.\d+\.\d+$/.test(tag)) stop("Say which release to sign, e.g. node scripts/sign-release.mjs v0.2.0");
const version = tag.slice(1);

if (!existsSync(tauri)) stop("The Tauri CLI does the signing and is not installed here. Run `npm ci` first.");
if (!existsSync(keyPath)) {
  stop(
    `There is no signing key at ${keyPath}. Put your backup of it there. A new key ` +
      "cannot replace it: no Geode that is already installed would accept what it signs.",
  );
}

// Every file an installed Geode can update itself with, and what the updater
// looks each one up by: its own kind of package first, then the plain platform.
const bundles = {
  [`${productName}_${version}_amd64.AppImage`]: ["linux-x86_64"],
  [`${productName}_${version}_amd64.deb`]: ["linux-x86_64-deb"],
  [`${productName}-${version}-1.x86_64.rpm`]: ["linux-x86_64-rpm"],
  [`${productName}_${version}_x64-setup.exe`]: ["windows-x86_64"],
  [`${productName}_${version}_universal.app.tar.gz`]: ["darwin-aarch64", "darwin-x86_64"],
};

const releases = JSON.parse(gh("api", `repos/${repo}/releases?per_page=100`));
const named = releases.filter((release) => release.tag_name === tag);
if (named.length === 0) stop(`There is no release called ${tag} on ${repo}. Run the release workflow first.`);
if (named.length > 1) stop(`There are ${named.length} releases called ${tag} on ${repo}. Delete the wrong one first.`);
const [release] = named;
if (!release.draft) {
  stop(
    `${tag} is already published, and signing it now would offer it to everybody at once. ` +
      "Turn it back into a draft first.",
  );
}

// The commit publishing will put the tag on, which is an existing tag's own if
// there is one.
const refs = JSON.parse(gh("api", `repos/${repo}/git/matching-refs/tags/${tag}`));
const tagged = refs.some((ref) => ref.ref === `refs/tags/${tag}`);
const at = tagged ? `tags/${tag}` : release.target_commitish;
const { sha, commit } = JSON.parse(gh("api", `repos/${repo}/commits/${at}`));

// `run-name` in build.yml is what a release run is called. The newest one is
// the one whose files the draft holds, since each run replaces the last one's.
// Only runs started by hand, or a commit called "Release v0.2.0" would pass for it.
const query = `run list --repo ${repo} --workflow build.yml --event workflow_dispatch`;
const about = "displayTitle,headSha,status,conclusion,url";
const runs = JSON.parse(gh(...query.split(" "), "--json", about));
const run = runs.find((run) => run.displayTitle === `Release ${tag}`);
if (!run) stop(`No run of the release workflow built ${tag}, so there is no saying where its files came from.`);
if (run.status !== "completed") stop(`The workflow is still building ${tag}: ${run.url}`);
if (run.conclusion !== "success") stop(`The workflow that built ${tag} did not succeed: ${run.url}`);
if (run.headSha !== sha) {
  stop(
    `${tag} points at commit ${sha}, but its files were built from ${run.headSha}. ` +
      "Delete the draft and run the release workflow again.",
  );
}

// The Mac is left out of releases for now. A build of it that failed still stops
// here, because the run it was part of did not succeed.
const mac = `${productName}_${version}_universal.app.tar.gz`;
if (!release.assets.some((asset) => asset.name === mac)) {
  delete bundles[mac];
  console.log(`${tag} has no Mac version.`);
}

for (const name of ["geode.pub", ...Object.keys(bundles)]) {
  const asset = release.assets.find((asset) => asset.name === name);
  if (!asset) {
    stop(
      name === "geode.pub"
        ? `${tag} has no geode.pub, so it was built without TAURI_SIGNING_PUBLIC_KEY and could never check an update.`
        : `${tag} has no ${name}. Either a build is missing, or the version in tauri.conf.json was not ${version}.`,
    );
  }
  if (asset.uploader?.login !== "github-actions[bot]") {
    stop(`${name} was put on the draft by ${asset.uploader?.login}, not by the release workflow.`);
  }
}

const work = mkdtempSync(join(tmpdir(), "geode-sign-"));
process.on("exit", () => rmSync(work, { recursive: true, force: true }));
console.log(`Downloading ${tag} from ${repo}…`);
const wanted = ["geode.pub", ...Object.keys(bundles)].flatMap((name) => ["--pattern", name]);
gh("release", "download", tag, "--repo", repo, "--dir", work, ...wanted);
// Read once, so what is shown, signed and checked is the same bytes.
const publicKey = readFileSync(join(work, "geode.pub"), "utf8");
const files = Object.keys(bundles).map((name) => ({ name, bytes: readFileSync(join(work, name)) }));

console.log(`
${productName} ${version}, a draft on ${repo}

  Commit    ${sha}
            ${commit.message.split("\n")[0]}
            ${commit.author.name}, ${commit.author.date}
  Built by  ${run.url}
`);
for (const { name, bytes } of files) {
  console.log(`  ${name}  ${(bytes.length / 1e6).toFixed(1)} MB`);
  console.log(`    sha256 ${createHash("sha256").update(bytes).digest("hex")}`);
}

if (ask("\nSign these, so that every installed Geode will accept them? Type yes: ") !== "yes") {
  stop("Nothing was signed.");
}
const password =
  process.env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD ??
  ask("Password of the signing key (just Enter if it has none): ", true);

const platforms = {};
for (const { name, bytes } of files) {
  const signed = spawnSync(tauri, ["signer", "sign", "--app-version", version, join(work, name)], {
    encoding: "utf8",
    env: {
      ...process.env,
      TAURI_SIGNING_PRIVATE_KEY: undefined,
      TAURI_SIGNING_PRIVATE_KEY_PATH: keyPath,
      TAURI_SIGNING_PRIVATE_KEY_PASSWORD: password,
    },
  });
  if (signed.status !== 0) stop(`${name} could not be signed, so nothing was uploaded:\n${signed.stderr.trim()}`);
  const signature = readFileSync(join(work, `${name}.sig`), "utf8");
  if (!accepted(bytes, signature, publicKey, version)) {
    stop(
      `An installed Geode would refuse the signature on ${name}, so nothing was uploaded. The ` +
        `likely reason is that ${keyPath} is not the other half of the key ${tag} was built with.`,
    );
  }
  for (const platform of bundles[name]) {
    platforms[platform] = {
      signature,
      url: `https://github.com/${repo}/releases/download/${tag}/${name}`,
    };
  }
  console.log(`  Signed and checked ${name}`);
}

const manifest = {
  version,
  // Left out rather than blank: Geode opens "What changed" on whatever is here.
  notes: release.body?.trim() || undefined,
  pub_date: new Date().toISOString(),
  platforms,
};
writeFileSync(join(work, "latest.json"), `${JSON.stringify(manifest, null, 2)}\n`);
const made = [...files.map(({ name }) => `${name}.sig`), "latest.json"].map((name) => join(work, name));
gh("release", "upload", tag, "--repo", repo, "--clobber", ...made);
console.log(`\n${tag} is signed and still a draft. Publishing it offers it to everybody:\n${release.html_url}`);
