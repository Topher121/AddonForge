#!/usr/bin/env node
// Opens the winget pull request for a published release.
//
//   node scripts/winget-pr.mjs <version> <tag> <setup.exe> [--dry-run]
//
// Copies the newest manifest set in packaging/winget/ to a new version folder,
// points it at the release's signed installer (hash taken from the exact file
// that was uploaded), validates it with `winget validate`, then commits it to
// the studio fork of microsoft/winget-pkgs through the GitHub API and opens
// the PR. No clone of winget-pkgs is needed. Called by build.ps1 -Release.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const ID = "PocketForgeStudios.AddonForge";
const UPSTREAM = "microsoft/winget-pkgs";
const FORK = "Topher121/winget-pkgs";
const REPO = "Topher121/AddonForge";
const ROOT = path.join(path.dirname(new URL(import.meta.url).pathname.replace(/^\/(\w:)/, "$1")), "..");
const PKG = path.join(ROOT, "packaging", "winget", ID);

const [version, tag, setup] = process.argv.slice(2).filter((a) => !a.startsWith("--"));
const dryRun = process.argv.includes("--dry-run");
if (!/^\d+\.\d+\.\d+$/.test(version || "") || !tag || !setup) {
  console.error("usage: winget-pr.mjs <x.y.z> <tag> <setup.exe> [--dry-run]");
  process.exit(2);
}

const gh = (args, input) =>
  execFileSync("gh", args, { encoding: "utf8", input, stdio: ["pipe", "pipe", "pipe"] }).trim();
const api = (args, input) => gh(["api", ...args], input);

// ---- manifests ------------------------------------------------------------
const byVersion = (a, b) => {
  const pa = a.split(".").map(Number), pb = b.split(".").map(Number);
  for (let i = 0; i < Math.max(pa.length, pb.length); i++) if ((pa[i] || 0) !== (pb[i] || 0)) return (pa[i] || 0) - (pb[i] || 0);
  return 0;
};
const versions = fs.readdirSync(PKG).filter((d) => /^\d+(\.\d+)+$/.test(d)).sort(byVersion);
const template = versions.filter((v) => v !== version).pop();
if (!template) throw new Error(`no earlier manifest in ${PKG} to copy`);

const sha = createHash("sha256").update(fs.readFileSync(setup)).digest("hex").toUpperCase();
const setupName = path.basename(setup);
const today = new Date().toISOString().slice(0, 10);
const outDir = path.join(PKG, version);
fs.mkdirSync(outDir, { recursive: true });
const files = {};
for (const f of fs.readdirSync(path.join(PKG, template))) {
  let t = fs.readFileSync(path.join(PKG, template, f), "utf8").replace(/\r\n/g, "\n");
  t = t
    .replace(/^PackageVersion: .*$/m, `PackageVersion: ${version}`)
    .replace(/^(\s*)DisplayVersion: .*$/m, `$1DisplayVersion: ${version}`)
    .replace(/^ReleaseDate: .*$/m, `ReleaseDate: ${today}`)
    .replace(/^(\s*)InstallerUrl: .*$/m, `$1InstallerUrl: https://github.com/${REPO}/releases/download/${tag}/${setupName}`)
    .replace(/^(\s*)InstallerSha256: .*$/m, `$1InstallerSha256: ${sha}`)
    .replace(/^ReleaseNotesUrl: .*$/m, `ReleaseNotesUrl: https://github.com/${REPO}/releases/tag/${tag}`);
  fs.writeFileSync(path.join(outDir, f), t);
  files[f] = t;
}
console.log(`winget: wrote ${Object.keys(files).length} manifests for ${version} (from ${template})`);

try {
  execFileSync("winget", ["validate", "--manifest", outDir], { stdio: "pipe" });
} catch (e) {
  throw new Error(`winget validate failed:\n${e.stdout || e.message}`);
}

// The installer GitHub serves must be the file we hashed.
const live = await fetch(`https://github.com/${REPO}/releases/download/${tag}/${setupName}`);
if (!live.ok) throw new Error(`release installer not downloadable (HTTP ${live.status})`);
const liveSha = createHash("sha256").update(Buffer.from(await live.arrayBuffer())).digest("hex").toUpperCase();
if (liveSha !== sha) throw new Error("the released installer's hash differs from the local file");

if (dryRun) {
  console.log("winget: dry run, no PR opened");
  process.exit(0);
}

// ---- pull request ---------------------------------------------------------
const dir = `manifests/${ID[0].toLowerCase()}/${ID.replace(".", "/")}/${version}/`;
// Until the first listing is merged, a "new version" PR would be refused: the
// package does not exist upstream yet. Say so rather than open a doomed PR.
try {
  api([`repos/${UPSTREAM}/contents/${dir.split("/").slice(0, 4).join("/")}`, "--jq", ".[0].name"]);
} catch {
  console.log(`winget: ${ID} is not merged into winget-pkgs yet. Point the open listing PR at ${version} instead (manifests are in ${outDir}).`);
  process.exit(0);
}
const branch = `${ID}-${version}`;
const open = gh(["pr", "list", "--repo", UPSTREAM, "--head", branch, "--state", "open", "--json", "url", "--jq", ".[0].url"]);
if (open) {
  console.log(`winget: PR already open ${open}`);
  process.exit(0);
}
try { api(["-X", "POST", `repos/${FORK}/merge-upstream`, "-f", "branch=master"]); } catch { /* already in step */ }
const base = api([`repos/${UPSTREAM}/git/ref/heads/master`, "--jq", ".object.sha"]);
const baseTree = api([`repos/${UPSTREAM}/git/commits/${base}`, "--jq", ".tree.sha"]);
const tree = Object.entries(files).map(([f, content]) => ({ path: dir + f, mode: "100644", type: "blob", content }));
const tmp = path.join(os.tmpdir(), `winget-tree-${process.pid}.json`);
fs.writeFileSync(tmp, JSON.stringify({ base_tree: baseTree, tree }));
const treeSha = api(["-X", "POST", `repos/${FORK}/git/trees`, "--input", tmp, "--jq", ".sha"]);
fs.rmSync(tmp, { force: true });
const title = `New version: ${ID} version ${version}`;
const commit = api(["-X", "POST", `repos/${FORK}/git/commits`, "-f", `message=${title}`, "-f", `tree=${treeSha}`, "-f", `parents[]=${base}`, "--jq", ".sha"]);
try {
  api(["-X", "POST", `repos/${FORK}/git/refs`, "-f", `ref=refs/heads/${branch}`, "-f", `sha=${commit}`]);
} catch {
  api(["-X", "PATCH", `repos/${FORK}/git/refs/heads/${branch}`, "-f", `sha=${commit}`, "-F", "force=true"]);
}
const body = `- [x] Have you signed the [Contributor License Agreement](https://cla.opensource.microsoft.com/microsoft/winget-pkgs)?
- [x] Have you checked that there aren't other open pull requests for the same manifest update/change?
- [x] This PR only modifies one (1) manifest
- [x] Have you validated your manifest locally with \`winget validate --manifest <path>\`?
- [x] Does your manifest conform to the 1.10 schema?

AddonForge ${tag}. The installer is Authenticode-signed by Pocket Forge Studios Ltd. Release notes: https://github.com/${REPO}/releases/tag/${tag}`;
const url = gh(["pr", "create", "--repo", UPSTREAM, "--base", "master", "--head", `${FORK.split("/")[0]}:${branch}`, "--title", title, "--body", body]);
console.log(`winget: opened ${url}`);
