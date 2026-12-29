// Share page: shows the addon list inside an AddonForge share link
// (share.html#AF1:...). The code sits after the # so it never reaches a
// server; it is decoded here, in the page. Everything in it is untrusted:
// names go in as text, and links are only built from ids that match the
// shapes AddonForge itself uses.
(function () {
  "use strict";
  var PREFIX = "AF1:";
  var MAX_CHARS = 64 * 1024;
  var MAX_JSON = 512 * 1024;
  var MAX_ADDONS = 500;
  var BAD = "That isn't an AddonForge share link. Ask whoever sent it to copy it again from AddonForge.";
  var DAMAGED = "That share link is damaged. Was it copied in full?";

  /** The code from a pasted link, a bare code, or a page hash. */
  function codeFrom(text) {
    var s = String(text || "");
    var hash = s.lastIndexOf("#");
    if (hash !== -1) s = s.slice(hash + 1);
    s = s.replace(/^%41%46%31%3a/i, PREFIX).replace(/^(AF1)%3a/i, "$1:");
    return s.replace(/[\s`]/g, "");
  }

  function bytesFrom(body) {
    if (!/^[A-Za-z0-9_-]*=*$/.test(body)) throw new Error(BAD);
    var b64 = body.replace(/=+$/, "").replace(/-/g, "+").replace(/_/g, "/");
    while (b64.length % 4) b64 += "=";
    var bin;
    try { bin = atob(b64); } catch (e) { throw new Error(BAD); }
    var out = new Uint8Array(bin.length);
    for (var i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
  }

  /** Inflates raw deflate, refusing anything that grows past MAX_JSON. */
  async function inflate(bytes) {
    if (typeof DecompressionStream !== "function") {
      throw new Error("This browser can't open share links. Try an up-to-date Chrome, Edge, Firefox or Safari.");
    }
    var reader = new Blob([bytes]).stream().pipeThrough(new DecompressionStream("deflate-raw")).getReader();
    var parts = [];
    var total = 0;
    try {
      for (;;) {
        var r = await reader.read();
        if (r.done) break;
        total += r.value.length;
        if (total > MAX_JSON) {
          reader.cancel().catch(function () {});
          throw new Error("That share link is too big.");
        }
        parts.push(r.value);
      }
    } catch (e) {
      if (e && e.message === "That share link is too big.") throw e;
      throw new Error(DAMAGED);
    }
    var all = new Uint8Array(total);
    var at = 0;
    parts.forEach(function (p) { all.set(p, at); at += p.length; });
    return new TextDecoder().decode(all);
  }

  /** Decodes a share code into {flavor, addons:[{name, key, source}]}. */
  async function decode(text) {
    var code = codeFrom(text);
    if (code.length > MAX_CHARS) throw new Error("That share link is too long.");
    if (code.slice(0, PREFIX.length).toUpperCase() !== PREFIX) throw new Error(BAD);
    var json = await inflate(bytesFrom(code.slice(PREFIX.length)));
    var data;
    try { data = JSON.parse(json); } catch (e) { throw new Error(DAMAGED); }
    if (!data || typeof data !== "object" || !Array.isArray(data.addons)) throw new Error(DAMAGED);
    if (data.addons.length > MAX_ADDONS) throw new Error("That share link lists too many addons.");
    var addons = data.addons.map(function (a) {
      a = a && typeof a === "object" ? a : {};
      var src = a.source && typeof a.source === "object" ? a.source : null;
      return {
        name: String(a.name || "").slice(0, 80),
        key: String(a.key || "").slice(0, 200),
        source: src ? { kind: String(src.kind || ""), id: src.id } : null,
      };
    });
    return { code: code, flavor: String(data.flavor || ""), addons: addons };
  }

  var GH = /^[A-Za-z0-9_.-]{1,100}\/[A-Za-z0-9_.-]{1,100}$/;
  var NUM = /^[0-9]{1,12}$/;
  var SLUG = /^[A-Za-z0-9_-]{1,100}$/;

  /** Where the source lives, or null if the id isn't a shape we trust. */
  function sourceLink(src) {
    if (!src) return null;
    var id = String(src.id == null ? "" : src.id);
    switch (src.kind) {
      case "github": return GH.test(id) && id.split("/").every(function (part) { return part !== "." && part !== ".."; })
        ? { label: "GitHub", url: "https://github.com/" + id } : null;
      case "curse": return NUM.test(id) ? { label: "CurseForge", url: "https://www.curseforge.com/projects/" + id } : null;
      case "wowi": return NUM.test(id) ? { label: "WoWInterface", url: "https://www.wowinterface.com/downloads/info" + id } : null;
      case "tukui": return SLUG.test(id) ? { label: "TukUI", url: "https://www.tukui.org/download.php?ui=" + encodeURIComponent(id) } : null;
      case "wago": return SLUG.test(id) ? { label: "Wago", url: "https://addons.wago.io/addons/" + encodeURIComponent(id) } : null;
      default: return null;
    }
  }

  /** One display row per addon: catalogue entries use the catalogue's own name and page. */
  function rowsFor(addons, catalog) {
    var legacy = new Map();
    Object.keys(catalog).forEach(function (id) {
      if (catalog[id].legacyKey) legacy.set(catalog[id].legacyKey, id);
    });
    return addons.map(function (a) {
      var id = a.key.indexOf("cat:") === 0 ? a.key.slice(4) : legacy.get(a.key.toLowerCase());
      var entry = id && Object.prototype.hasOwnProperty.call(catalog, id) ? catalog[id] : null;
      return {
        name: entry ? entry.n : (a.name || "(no name)"),
        page: entry ? "addons/" + id + ".html" : null,
        // Never link a link-only addon's CurseForge project page: its big Download
        // button is usually the Retail build. Its page on this site explains.
        source: entry && !entry.i ? null : sourceLink(a.source),
        linkOnly: entry ? !entry.i : false,
        linkLabel: entry && !entry.i ? entry.label : null,
      };
    }).sort(function (x, y) { return x.name.localeCompare(y.name); });
  }

  if (typeof module !== "undefined" && module.exports) {
    module.exports = { codeFrom: codeFrom, decode: decode, sourceLink: sourceLink, rowsFor: rowsFor };
  }
  if (typeof document === "undefined") return;

  var root = document.getElementById("share");
  if (!root) return;
  var catalog = {};
  try { catalog = JSON.parse(document.getElementById("catalog-data").textContent) || {}; } catch (e) { catalog = {}; }

  function el(tag, cls, text) {
    var n = document.createElement(tag);
    if (cls) n.className = cls;
    if (text != null) n.textContent = text;
    return n;
  }
  function show(id) {
    ["share-empty", "share-error", "share-list"].forEach(function (x) {
      document.getElementById(x).hidden = x !== id;
    });
  }

  async function render() {
    var hash = location.hash.slice(1);
    if (!hash) { show("share-empty"); return; }
    var data;
    try {
      data = await decode(hash);
    } catch (e) {
      document.getElementById("share-error-text").textContent = e.message || DAMAGED;
      show("share-error");
      return;
    }
    var rows = rowsFor(data.addons, catalog);
    document.getElementById("share-count").textContent =
      rows.length === 1 ? "1 addon" : rows.length + " addons";
    var body = document.getElementById("share-rows");
    body.textContent = "";
    rows.forEach(function (r) {
      var tr = el("tr");
      var name = el("td");
      if (r.page) {
        var a = el("a", null, r.name);
        a.href = r.page;
        name.appendChild(a);
      } else {
        name.appendChild(el("span", "plain-name", r.name));
      }
      if (r.linkOnly) name.appendChild(el("span", "tag", "link only"));
      var src = el("td", "c-src");
      if (r.source) {
        var s = el("a", null, r.source.label);
        s.href = r.source.url;
        s.rel = "noopener noreferrer";
        src.appendChild(s);
      } else {
        src.textContent = r.linkOnly ? (r.linkLabel || "See addon page") : "No source";
      }
      tr.appendChild(name);
      tr.appendChild(src);
      body.appendChild(tr);
    });
    var copy = document.getElementById("share-copy");
    copy.onclick = function () {
      var done = function (ok) {
        document.getElementById("share-copied").textContent = ok
          ? "Copied. In AddonForge, open Settings, paste it into the share box and choose Show what's in it."
          : "Couldn't copy. Copy this page's address instead; AddonForge accepts that too.";
      };
      if (navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard.writeText(location.href).then(function () { done(true); }, function () { done(false); });
      } else {
        done(false);
      }
    };
    show("share-list");
  }

  window.addEventListener("hashchange", render);
  render();
})();
