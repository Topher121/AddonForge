// Behaviour checks for the website share page (site/share.js): decoding,
// size caps, and that links are only built from trusted id shapes.
//   node scripts/test-share.js
"use strict";
const zlib = require("zlib");
const s = require("../site/share.js");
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
  console.log("share.js: all checks passed");
})().catch(e => { console.error(e); process.exit(1); });
