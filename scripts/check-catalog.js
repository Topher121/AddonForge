#!/usr/bin/env node
// Weekly catalogue health check (run by .github/workflows/catalog-check.yml).
//
//   node scripts/check-catalog.js            print the report, then open/update/close the issue
//   node scripts/check-catalog.js --dry-run  print the report only
//
// Catches what broke Farmer and Equip Recommended Gear in 2026: a GitHub repo
// that was deleted, renamed or archived, a repo with no releases, an author who
// stopped publishing Forever builds (an older release had one, the newest has
// none), a `forever: false` entry whose author now ships one, and a WoWInterface
// page that is gone. CurseForge is not checked: that needs the API key, which
// never goes near CI. Uses only GITHUB_TOKEN; nothing is written to the repo.
"use strict";
const fs = require("fs");
const path = require("path");

const REPO = "Topher121/AddonForge";
const TITLE = "Weekly catalogue check";
const token = process.env.GITHUB_TOKEN || "";
const dryRun = process.argv.includes("--dry-run");
// CATALOG_FILE lets a test point it at an older copy of the catalogue.
const cat = JSON.parse(fs.readFileSync(process.env.CATALOG_FILE || path.join(__dirname, "..", "catalog", "forever.json"), "utf8"));

const headers = { "User-Agent": "AddonForge-catalogue-check", Accept: "application/vnd.github+json" };
if (token) headers.Authorization = `Bearer ${token}`;

async function gh(url, init = {}) {
  const r = await fetch(url.startsWith("http") ? url : `https://api.github.com/${url}`, { ...init, headers: { ...headers, ...(init.headers || {}) } });
  return { status: r.status, body: r.status === 204 ? null : await r.json().catch(() => null) };
}

/** Does this release carry a Forever build? true / false / null (can't tell). */
async function hasForever(rel, hint) {
  const assets = rel.assets || [];
  if (hint && assets.some((a) => a.name.toLowerCase().includes(hint.toLowerCase()))) return true;
  const meta = assets.find((a) => a.name === "release.json");
  if (!meta) return hint ? false : null;
  try {
    const j = await (await fetch(meta.browser_download_url, { headers: { "User-Agent": headers["User-Agent"] } })).json();
    return (j.releases || []).some((r) => (r.metadata || []).some((m) => m.flavor === "forever" || (m.interface >= 16000 && m.interface < 17000)));
  } catch {
    return null;
  }
}

async function checkGithub(e) {
  const out = [];
  const repo = await gh(`repos/${e.github}`);
  if (repo.status === 404) return [`GitHub repo \`${e.github}\` is gone (404). Make it link-only or point it elsewhere, and add it to \`github_gone\`.`];
  if (repo.status !== 200) return [`GitHub repo \`${e.github}\` answered HTTP ${repo.status}.`];
  if (repo.body.full_name.toLowerCase() !== e.github.toLowerCase()) out.push(`moved to \`${repo.body.full_name}\`: update \`github\` and add the old name to \`github_moved_from\`.`);
  if (repo.body.archived) out.push(`\`${e.github}\` is archived by its author (no more updates).`);
  const rels = await gh(`repos/${e.github}/releases?per_page=8`);
  const stable = (rels.body || []).filter((r) => !r.draft && !r.prerelease);
  if (!stable.length) {
    if (!(rels.body || []).length) out.push("has no GitHub releases at all, so AddonForge can't install it.");
    return out;
  }
  if (e.forever === false) {
    if (await hasForever(stable[0], e.asset_hint)) out.push(`\`forever: false\`, but ${stable[0].tag_name} has a Forever build. Flip the flag and drop the notice.`);
    return out;
  }
  const latest = await hasForever(stable[0], e.asset_hint);
  if (latest === false) {
    for (const r of stable.slice(1)) {
      if (await hasForever(r, e.asset_hint)) {
        out.push(`stopped publishing Forever builds: ${r.tag_name} had one, the newest (${stable[0].tag_name}) doesn't. Set \`forever: false\` with a notice, and take it out of any starter pack.`);
        break;
      }
    }
  }
  return out;
}

async function checkWowi(e) {
  try {
    const r = await fetch(`https://api.mmoui.com/v3/game/WOW/filedetails/${e.wowi}.json`, { headers: { "User-Agent": headers["User-Agent"] } });
    const j = r.ok ? await r.json() : null;
    if (!Array.isArray(j) || !j.length) return [`WoWInterface page ${e.wowi} is gone (HTTP ${r.status}).`];
  } catch (err) {
    return [`WoWInterface page ${e.wowi} could not be read (${err.message}).`];
  }
  return [];
}

(async () => {
  const problems = [];
  let checked = 0;
  for (const e of cat.addons) {
    const found = [];
    if (e.github) found.push(...(await checkGithub(e)));
    if (e.wowi && !e.github) found.push(...(await checkWowi(e)));
    if (e.github || e.wowi) checked++;
    const packs = (cat.bundles || []).filter((b) => (b.addons || []).includes(e.id)).map((b) => b.name);
    for (const f of found) problems.push(`- **${e.name}** (\`${e.id}\`${packs.length ? `, in ${packs.join(", ")}` : ""}): ${f}`);
  }
  const stamp = new Date().toISOString().slice(0, 10);
  const report = problems.length
    ? `The ${stamp} check found ${problems.length} problem${problems.length === 1 ? "" : "s"} in \`catalog/forever.json\` (${checked} GitHub / WoWInterface entries checked; CurseForge isn't checked here):\n\n${problems.join("\n")}\n\nFix the entries, bump \`updated\`, run \`node scripts/validate-catalog.js\` and re-sign. This issue closes itself after a clean weekly run.`
    : `The ${stamp} check found nothing wrong (${checked} GitHub / WoWInterface entries checked).`;
  console.log(report);
  if (dryRun) return;
  if (!token) throw new Error("GITHUB_TOKEN is needed to open the issue (or pass --dry-run)");

  const open = await gh(`repos/${REPO}/issues?state=open&per_page=100`);
  const existing = (open.body || []).find((i) => !i.pull_request && i.title === TITLE);
  const send = (url, method, body) => gh(url, { method, body: JSON.stringify(body), headers: { "Content-Type": "application/json" } });
  if (problems.length && existing) {
    await send(`repos/${REPO}/issues/${existing.number}`, "PATCH", { body: report });
    console.log(`updated issue #${existing.number}`);
  } else if (problems.length) {
    const r = await send(`repos/${REPO}/issues`, "POST", { title: TITLE, body: report });
    console.log(`opened issue #${r.body?.number}`);
  } else if (existing) {
    await send(`repos/${REPO}/issues/${existing.number}/comments`, "POST", { body: report });
    await send(`repos/${REPO}/issues/${existing.number}`, "PATCH", { state: "closed" });
    console.log(`closed issue #${existing.number}`);
  }
})().catch((err) => {
  console.error(err);
  process.exit(1);
});
