// Behaviour checks for the website share page (site/share.js): decoding,
// size caps, and that links are only built from trusted id shapes.
//   node scripts/test-share.js
"use strict";
const zlib = require("zlib");
const s = require("../site/share.js");
const site = require("./build-site.js");
const { addons } = require("../catalog/forever.json");
const mk = (obj) => "AF1:" + zlib.deflateRawSync(Buffer.from(JSON.stringify(obj)), { level: 9 }).toString("base64url");
const assert = require("assert");
(async () => {
  const file = { addonforge: 1, flavor: "forever", exported: 1, addons: [
    { name: "Questie", key: "cat:questie", source: { kind: "github", id: "Questie/Questie" } },
    { name: "Leatrix", key: "cat:leatrix-plus", source: { kind: "curse", id: 5 } },
    { name: "<img src=x onerror=alert(1)>", key: "github:evil", source: { kind: "github", id: "javascript:alert(1)" } },
    { name: "Thing", key: "curse:123", source: { kind: "curse", id: 123 } },
  ]};
  const code = mk(file);
  const d = await s.decode(code);
  assert.equal(d.addons.length, 4);
  assert.equal((await s.decode("https://topher121.github.io/AddonForge/share.html#" + code)).addons.length, 4);
  assert.equal((await s.decode("AF1%3A" + code.slice(4))).addons.length, 4);
  assert.equal((await s.decode(" `" + code + "` ")).addons.length, 4);
  const rows = s.rowsFor(d.addons, { questie: { n: "Questie", i: true }, "leatrix-plus": { n: "Leatrix Plus", i: false } });
  const q = rows.find(r => r.name === "Questie"); assert.equal(q.page, "addons/questie.html"); assert.equal(q.source.url, "https://github.com/Questie/Questie");
  const l = rows.find(r => r.name === "Leatrix Plus"); assert.ok(l.linkOnly); assert.equal(l.source, null);
  const e = rows.find(r => r.name.startsWith("<img")); assert.equal(e.source, null); assert.equal(e.page, null);
  assert.equal(rows.find(r => r.name === "Thing").source.url, "https://www.curseforge.com/projects/123");
  for (const bad of ["", "hello", "AF1:!!!", "AF1:AAAA", "AF1:" + "A".repeat(70000)]) await assert.rejects(s.decode(bad));
  const bomb = "AF1:" + zlib.deflateRawSync(Buffer.alloc(3e6, 32)).toString("base64url");
  await assert.rejects(s.decode(bomb), /too big/);
  await assert.rejects(s.decode(mk({ addons: Array(501).fill({ name: "x", key: "y" }) })), /too many/);
  await assert.rejects(s.decode(mk({ nope: 1 })), /damaged/);
  // Untrusted source ids must never become executable or off-site links.
  for (const kind of ["github", "curse", "wowi", "tukui", "wago"]) {
    for (const id of ["javascript:alert(1)", "https://evil.example/x", "../escape", "x?next=evil", "x#fragment"]) {
      assert.equal(s.sourceLink({ kind, id }), null, `${kind}: ${id}`);
    }
  }
  const untrusted = await s.decode(mk({ addons: [null, { name: "x".repeat(1000), key: "y".repeat(1000) }] }));
  assert.equal(untrusted.addons[0].name, "");
  assert.equal(untrusted.addons[1].name.length, 80);
  assert.equal(untrusted.addons[1].key.length, 200);
  // A GitHub releases URL is a manual link. A shared source mustn't override it.
  const twitch = addons.find(a => a.id === "twitch-emotes-forever");
  const page = site.addonPage(twitch);
  assert.ok(page.includes(`<a class="btn" href="${twitch.url}">GitHub</a>`));
  assert.ok(page.includes(twitch.notice));
  assert.doesNotMatch(page, /only allows downloads through CurseForge|Install and update it with AddonForge|choose Install/);
  const row = site.directory().split('href="addons/twitch-emotes-forever.html"')[1].split("</tr>")[0];
  assert.match(row, /link only[\s\S]*class="c-src">GitHub</);
  const catalog = JSON.parse(site.sharePage(null).match(/id="catalog-data">(.*?)<\/script>/)[1]);
  const [shared] = s.rowsFor([{ key: "cat:" + twitch.id, source: { kind: "github", id: "other/repo" } }], catalog);
  assert.ok(shared.linkOnly);
  assert.equal(shared.linkLabel, "GitHub");
  assert.equal(shared.source, null);
  // Direct GitHub installs keep their old key when their updater is withdrawn.
  const key = "github:TheMizeGuy/WowForeverTwitchEmotes";
  const legacy = await s.decode(mk({ ...file, addons: [{ name: "TwitchEmotes", key, source: null }] }));
  const [direct] = s.rowsFor(legacy.addons, catalog);
  assert.equal(direct.page, "addons/twitch-emotes-forever.html");
  assert.deepStrictEqual(direct, shared);
  assert.deepStrictEqual(s.rowsFor([{ key: key.toLowerCase(), source: { kind: "github", id: "other/repo" } }], catalog)[0], shared);
  assert.equal(s.rowsFor([{ key: key + "/other", source: null }], catalog)[0].page, null);
  assert.equal(catalog["leatrix-plus"].label, "CurseForge app");
  console.log("share.js: all checks passed");
})().catch(e => { console.error(e); process.exit(1); });
