// AddonForge UI. Plain JS, no framework: everything comes from Rust over IPC.
const T = window.__TAURI__;
const invoke = T.core.invoke;
const openUrl = (u) => T.opener.openUrl(u).catch((e) => toast(String(e), true));

const $ = (id) => document.getElementById(id);
const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));

// Forge glyphs: 24-unit die, clipped corners and a two-unit cut.
// Keep SVG inline so packaged webviews need no secondary resource fetch.
const glyphPaths = {
  "addon-stack": "M2 7l10-5 10 5-10 5z M2 12l10 5 10-5 M2 17l10 5 10-5",
  update: "M5 11l7-7 7 7 M12 5v12 M4 17v4h16v-4",
  attention: "M11 3h2l9 16-1 2H3l-1-2z M12 9v5 M12 17v1",
  check: "M3 12l6 6L21 5",
  pinned: "M14 2l8 8-2 2-2-1-5 6-6-6 6-5-1-2z M10 14l-8 8",
  ignored: "M3 3l18 18 M9 5Q16 3 22 12l-3 4 M5 8l-3 4q6 9 14 6 M9 9a4 4 0 0 0 6 6",
  key: "M9 13a6 6 0 1 1 3 3l-3 3H6v3H2v-4z M16 7l1 1",
  "not-checked": "M6 8a6 6 0 1 1 9 5l-3 2v2 M12 20v2",
  error: "M8 2h8l6 6v8l-6 6H8l-6-6V8z M8 8l8 8 M16 8l-8 8",
  "update-elsewhere": "M10 4H4L2 6v14l2 2h14l2-2v-6 M13 2h9v9 M22 2L10 14",
  forever: "M12 12C8 4 2 5 2 12s6 8 10 0 10-7 10 0-6 8-10 0Z",
  downloads: "M12 2v13 M6 10l6 6 6-6 M3 20h18",
  install: "M12 2v11 M7 8l5 5 5-5 M6 12l-4 5v4h20v-4l-4-5 M2 17h6l2 2h4l2-2h6",
  "zip-install": "M12 21H3V3h11l4 4v3 M8 3v2h2v2H8v2h2v2H8v4h3v-4 M18 13v9 M14 18h8",
  rescan: "M11 19H2V5h7l2 3h10v3 M19 16a4 4 0 1 1-8 0 4 4 0 1 1 8 0 M18 19l4 4",
  retry: "M3 4v6h6 M3 10A9 9 0 1 1 4 16",
  refresh: "M21 4v6h-6 M21 10A9 9 0 1 0 20 16",
  "check-updates": "M19 10a8 8 0 1 1-16 0 8 8 0 1 1 16 0 M17 16l5 6 M8 10l3-3 3 3 M11 8v6",
  folder: "M2 19V5h7l2 3h9v3 M2 19l3-8h17l-3 8z",
  close: "M5 5l14 14 M19 5L5 19",
  more: "M3 12l1-1 1 1-1 1z M11 12l1-1 1 1-1 1z M19 12l1-1 1 1-1 1z",
  copy: "M8 8h11l2 2v11H8z M4 16H3V3h11l2 2",
  clock: "M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0 M12 6v6l5 3",
  "settings-cog": "M10 2h4l1 3 2 1 3-1 2 4-3 2v2l3 2-2 4-3-1-2 1-1 3h-4l-1-3-2-1-3 1-2-4 3-2v-2L2 9l2-4 3 1 2-1z M15 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0",
};

function glyph(id) {
  return `<svg class="glyph" viewBox="0 0 24 24" aria-hidden="true" focusable="false"><path d="${glyphPaths[id]}"/></svg>`;
}

function mark(id, label, visible = false, tip = label) {
  return `<span class="mark-label" title="${esc(tip)}">${glyph(id)}<span class="${visible ? "" : "sr-only"}">${esc(label)}</span></span>`;
}

function iconButton(button, id, label, caption = "") {
  button.setAttribute("aria-label", label);
  button.title = label;
  button.classList.add("glyph-button");
  button.innerHTML = glyph(id) + esc(caption);
}


let packages = [];
let catalog = [];
let busy = false;
let settings = null;
let selfUpdate = null;
let activeFilter = "all";
let installedSort = { by: "status", descending: false };
let bundles = [];
const icons = new Map(); // "p:<package key>" / "c:<catalogue id>" -> data URL, or null when there is none
const needsAttention = (p) => p.status === "error" || p.status === "no-key" || p.status === "no-source" || p.status === "curse-update" || p.missing_deps.length > 0 || !p.supports_forever || !!p.wrong_edition;
const failedUpdate = (p) => p.status === "error" && p.updateFailed;
const plural = (n, word) => `${n} ${word}${n === 1 ? "" : "s"}`;
// What an update check found, in words. Link-only and no-source addons are not
// failures: they were never something AddonForge could update.
function checkSummary(list) {
  const live = list.filter((p) => !p.ignored);
  const updates = live.filter((p) => p.status === "update" && !p.pinned).length;
  const curse = live.filter((p) => p.status === "curse-update").length;
  const failed = live.filter((p) => p.status === "error").length;
  const parts = [];
  if (updates) parts.push(`${plural(updates, "update")} available`);
  if (curse) parts.push(`${plural(curse, "update")} on CurseForge`);
  if (!parts.length) parts.push("Everything AddonForge can update is up to date");
  let text = parts.join(", ") + ".";
  if (failed) text += ` ${plural(failed, "addon")} couldn't be checked, see Needs attention.`;
  return text;
}
// Patch-day check: the addon's newest Forever "## Interface:" is older than the game client's.
const behindPatch = (p) => !p.ignored && !!(settings?.client_interface && p.forever_interface && p.forever_interface < settings.client_interface);
const patchLabel = (n) => `${Math.floor(n / 10000)}.${Math.floor(n / 100) % 100}.${n % 100}`;
const byAddonName = (a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: "base" });

// ---------------------------------------------------------------- helpers
function iconTile(kind, id, name) {
  const src = icons.get(kind + ":" + id);
  const letter = esc(String(name || "?").replace(/^[^a-z0-9]+/i, "").charAt(0).toUpperCase() || "?");
  return `<span class="ico" data-ico="${esc(kind + ":" + id)}" aria-hidden="true">${src ? `<img src="${src}" alt="">` : letter}</span>`;
}
// Fetch icons for rows that don't have one yet and drop them into the DOM in place (no re-render).
async function loadIcons(kind, ids) {
  const want = ids.filter((id) => !icons.has(kind + ":" + id));
  if (!want.length) return;
  let got;
  try {
    got = await invoke(kind === "p" ? "package_icons" : "catalog_icons", kind === "p" ? { keys: want } : { ids: want });
  } catch (_) {
    return;
  }
  if (!got) return;
  for (const id of want) icons.set(kind + ":" + id, got[id] || null);
  for (const [id, src] of Object.entries(got)) {
    document.querySelectorAll(`[data-ico="${CSS.escape(kind + ":" + id)}"]`).forEach((el) => { el.innerHTML = `<img src="${src}" alt="">`; });
  }
}
// ForeverSVFix patches addon folders; a fresh folder needs its Apply / Refresh again.
function svfixReminder(msg) {
  return settings?.svfix ? `${msg}. ForeverSVFix: run Apply / Refresh before launching WoW` : msg;
}
function fmtCount(n) {
  if (n == null) return "";
  if (n >= 1e6) return (n / 1e6).toFixed(n >= 1e7 ? 0 : 1).replace(/\.0$/, "") + "M";
  if (n >= 1e3) return (n / 1e3).toFixed(n >= 1e4 ? 0 : 1).replace(/\.0$/, "") + "k";
  return String(n);
}
function ago(iso) {
  if (!iso) return "";
  const days = Math.floor((Date.now() - new Date(iso).getTime()) / 86400000);
  if (!Number.isFinite(days) || days < 0) return "";
  if (days === 0) return "updated today";
  if (days === 1) return "updated yesterday";
  if (days < 14) return `updated ${days} days ago`;
  if (days < 60) return `updated ${Math.floor(days / 7)} weeks ago`;
  if (days < 365) return `updated ${Math.floor(days / 30)} months ago`;
  return `updated ${Math.floor(days / 365)} year${days < 730 ? "" : "s"} ago`;
}

let toastTimer;
function toast(msg, bad = false) {
  const t = $("toast");
  t.textContent = msg;
  t.className = "toast show" + (bad ? " bad" : "");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (t.className = "toast"), bad ? 6000 : 3000);
}

function confirmModal(html, yes = "Continue") {
  return new Promise((resolve) => {
    const previousFocus = document.activeElement;
    $("modal-text").innerHTML = html;
    $("modal-yes").textContent = yes;
    $("modal").classList.remove("hidden");
    $("modal-no").focus();
    const onKey = (e) => {
      if (e.key === "Escape") { e.preventDefault(); done(false); }
      if (e.key === "Tab") {
        e.preventDefault();
        (document.activeElement === $("modal-no") ? $("modal-yes") : $("modal-no")).focus();
      }
    };
    const done = (v) => {
      $("modal").classList.add("hidden");
      $("modal-yes").onclick = $("modal-no").onclick = null;
      document.removeEventListener("keydown", onKey);
      previousFocus?.focus();
      resolve(v);
    };
    document.addEventListener("keydown", onKey);
    $("modal-yes").onclick = () => done(true);
    $("modal-no").onclick = () => done(false);
  });
}

function setBusy(b) {
  busy = b;
  document.querySelectorAll(".btn").forEach((el) => {
    if (el.id === "modal-yes" || el.id === "modal-no") return;
    el.disabled = b || (el.id === "btn-update-all" && !packages.some((p) => p.status === "update" && !p.pinned && !p.ignored));
  });
}

async function copyText(text) {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch (_) {
    const ta = document.createElement("textarea");
    ta.value = text;
    document.body.appendChild(ta);
    ta.select();
    const ok = document.execCommand("copy");
    ta.remove();
    return ok;
  }
}

document.addEventListener("click", (e) => {
  const navigation = e.target.closest("[data-navigate]");
  if (navigation) document.querySelector(`.tab[data-tab="${navigation.dataset.navigate}"]`)?.click();
  document.querySelectorAll(".more-actions[open]").forEach((menu) => {
    if (!menu.contains(e.target)) menu.open = false;
  });
  const a = e.target.closest("[data-url]");
  if (a && a.dataset.url) {
    e.preventDefault();
    openUrl(a.dataset.url);
  }
});

// ---------------------------------------------------------------- tabs
document.querySelectorAll(".tab").forEach((btn) =>
  btn.addEventListener("click", () => {
    document.querySelectorAll(".tab").forEach((b) => {
      b.classList.toggle("active", b === btn);
      if (b === btn) b.setAttribute("aria-current", "page");
      else b.removeAttribute("aria-current");
    });
    document.querySelectorAll(".panel").forEach((p) => p.classList.toggle("active", p.id === "tab-" + btn.dataset.tab));
    document.querySelector("main").scrollTop = 0;
    if ((btn.dataset.tab === "browse" || btn.dataset.tab === "start") && !catalog.length) loadCatalog(false);
    if (btn.dataset.tab === "settings") loadSettings();
  })
);

// ---------------------------------------------------------------- installed
function badge(p) {
  const map = {
    ok: "Up to date",
    update: "Update available",
    "curse-update": "Update on CurseForge",
    error: failedUpdate(p) ? "Update failed" : "Error",
    "curse-only": "CurseForge only",
    "link-only": "Link only",
    "no-source": "No source",
    "no-key": "Needs Wago key",
    unknown: "Not checked",
    checking: "Checking",
  };
  const symbol = { ok: "check", update: "update", "curse-update": "update-elsewhere",
    error: "error", "no-key": "key", unknown: "not-checked" }[p.status];
  if (symbol) {
    const keepWord = ["error", "no-key", "curse-update"].includes(p.status);
    return `<span class="badge stamped ${esc(p.status)}">${mark(symbol, map[p.status], keepWord)}</span>`;
  }
  return `<span class="badge ${p.status}">${p.status === "checking" ? '<span class="spinner"></span> ' : ""}${map[p.status] || p.status}</span>`;
}

const installedStatusOrder = { error: 0, update: 1, "curse-update": 1.5, checking: 2, unknown: 3, ok: 4, "curse-only": 5, "link-only": 5, "no-key": 6, "no-source": 7 };
const installedStatusRank = (p) => p.status === "update" && p.pinned ? 8 : installedStatusOrder[p.status] ?? 8;

function installedSourceLabel(p) {
  return (p.source_label || (p.source_url ? (p.curse_id ? "CurseForge" : "link") : "")).split(" · ")[0];
}

const installedSortHeads = document.querySelectorAll(".installed-sort-head");
function renderInstalledSortHeadings() {
  for (const head of installedSortHeads) {
    const by = head.dataset.sort;
    const active = installedSort.by === by;
    const describe = (descending) => by === "status"
      ? (descending ? "lowest priority first" : "highest priority first")
      : (descending ? "Z to A" : "A to Z");
    const next = describe(active && !installedSort.descending);
    head.classList.toggle("active", active);
    if (active) head.setAttribute("data-direction", installedSort.descending ? "desc" : "asc");
    else head.removeAttribute("data-direction");
    head.setAttribute("aria-label", `${head.textContent.trim()}${active ? `, ${describe(installedSort.descending)}` : ""}. Sort ${next}.`);
    head.title = `Sort ${next}`;
  }
}

for (const head of installedSortHeads) {
  head.onclick = () => {
    const by = head.dataset.sort;
    installedSort = { by, descending: installedSort.by === by && !installedSort.descending };
    renderInstalled();
  };
}

function visiblePackages() {
  const q = $("installed-filter").value.trim().toLowerCase();
  const showIgnored = $("show-ignored").checked;
  const { by, descending } = installedSort;
  const direction = descending ? -1 : 1;
  return packages
    .filter((p) => {
      if (p.ignored && !showIgnored) return false;
      if (activeFilter === "updates" && p.status !== "update" && p.status !== "curse-update" && !failedUpdate(p)) return false;
      if (activeFilter === "attention" && !needsAttention(p)) return false;
      if (activeFilter === "patch" && !behindPatch(p)) return false;
      return !q || `${p.name} ${p.folders.join(" ")} ${p.author || ""} ${p.source_label}`.toLowerCase().includes(q);
    })
    .sort((a, b) => {
      if (by === "name") return direction * byAddonName(a, b);
      if (by === "source") {
        const sourceA = installedSourceLabel(a);
        const sourceB = installedSourceLabel(b);
        if (!sourceA !== !sourceB) return sourceA ? -1 : 1;
        return direction * sourceA.localeCompare(sourceB, undefined, { sensitivity: "base" }) || byAddonName(a, b);
      }
      if (!!a.ignored !== !!b.ignored) return a.ignored ? 1 : -1;
      return direction * (installedStatusRank(a) - installedStatusRank(b)) || byAddonName(a, b);
    });
}

function renderInstalled() {
  renderInstalledSortHeadings();
  const list = $("installed-list");
  const rows = visiblePackages();
  $("stat-total").textContent = packages.length;
  $("stat-total-word").textContent = packages.length === 1 ? "addon" : "addons";
  const updatesDue = packages.filter((p) => p.status === "update" && !p.ignored).length;
  $("stat-updates").textContent = updatesDue;
  $("stat-updates-word").textContent = updatesDue === 1 ? "update" : "updates";
  $("stat-attention").textContent = packages.filter((p) => !p.ignored && needsAttention(p)).length;
  // Updates only CurseForge can hand over are counted apart from the ones we can install.
  const curseUpdates = packages.filter((p) => p.status === "curse-update" && !p.ignored).length;
  $("stat-curse").textContent = curseUpdates;
  $("stat-curse-wrap").classList.toggle("hidden", !curseUpdates);
  renderPatchNote();
  const eligible = packages.filter((p) => p.status === "update" && !p.pinned && !p.ignored).length;
  $("btn-update-all").textContent = eligible ? `Update all (${eligible})` : "Update all";
  if (!packages.length) {
    list.innerHTML = `<div class="empty"><strong>No addons found</strong>Nothing in this installation's AddOns folder yet.<br><button class="btn" data-navigate="start">Discover addons</button></div>`;
    $("summary").textContent = "";
    setBusy(busy);
    return;
  }
  list.innerHTML = rows.length
    ? rows
        .map((p) => {
          const flags = [
            p.supports_forever ? "" : `<span class="badge not-forever" title="No 16001 interface or _Forever toc found">not for Forever</span>`,
            p.pinned ? `<span class="badge stamped pinned">${mark("pinned", "pinned", false, "Pinned: updates held back")}</span>` : "",
            p.ignored ? `<span class="badge stamped managed">${mark("ignored", "Ignored")}</span>` : "",
          ].filter(Boolean).join(" ");
          const sourceLabel = installedSourceLabel(p);
          const src = p.source_url
            ? `<a href="#" data-url="${esc(p.source_url)}">${esc(sourceLabel)}</a>`
            : `<span class="muted">${esc(sourceLabel || "—")}</span>`;
          // A link-only row has a source we are not allowed to download from,
          // so it never offers Install or Update.
          const canUpdate = p.source && !["no-key", "curse-only", "curse-update", "link-only"].includes(p.status);
          const retry = failedUpdate(p);
          const btnLabel = retry ? "Retry" : p.status === "update" ? "Update" : p.managed || p.recorded ? "Reinstall" : "Install";
          const noteCls = p.status === "error" ? "note err" : p.status === "curse-update" ? "note warn" : "note";
          const notice = p.notice ? `<div class="note warn">${esc(p.notice)}</div>` : "";
          const edition = p.wrong_edition ? `<div class="note warn">These files are for ${esc(p.wrong_edition)}, so the game won't load them. Remove it and install the version for your game.</div>` : "";
          const patch = behindPatch(p) ?`<div class="note warn">Not updated for ${patchLabel(settings.client_interface)} yet (made for ${patchLabel(p.forever_interface)})</div>` : "";
          const deps = p.missing_deps.length
            ? `<div class="note warn">Needs: ${p.missing_deps
                .map((d) => (d.catalog_id ? `<b>${esc(d.name || d.folder)}</b> <button class="mini" data-act="dep" data-id="${esc(d.catalog_id)}">install</button>` : `<b>${esc(d.folder)}</b> <i>(not in catalogue)</i>`))
                .join(", ")}</div>`
            : "";
          const entry = catalog.find((c) => c.id === p.catalog_id);
          const sub = esc(entry?.category || p.author || `${p.folders.length} folder${p.folders.length === 1 ? "" : "s"}`);
          return `<div class="item ${p.ignored ? "ignored" : ""} ${["no-source", "curse-only", "link-only"].includes(p.status) ? "dim" : ""}" data-key="${esc(p.key)}">
        <div class="c-name">${iconTile("p", p.key, p.name)}<div class="nm-wrap"><button class="nm addon-detail" data-package-detail="${esc(p.key)}" aria-haspopup="dialog" title="View addon details">${esc(p.name)}</button>${flags ? `<span class="flags">${flags}</span>` : ""}${sub ? `<div class="sub-line">${sub}</div>` : ""}</div></div>
        <div class="c-src">${src}</div>
        <div class="c-status">${badge(p)}${p.remote_prerelease && p.status === "update" ? ' <span class="badge pre">beta</span>' : ""}</div>
        <div class="c-act">
          ${canUpdate && (p.status === "update" || retry) && !p.pinned ? `<button class="btn small primary glyph-button" data-act="update" title="${btnLabel} ${esc(p.name)}" aria-label="${btnLabel} ${esc(p.name)}">${glyph(retry ? "retry" : "update")}</button>` : ""}
          <details class="more-actions"><summary aria-label="Options for ${esc(p.name)}" title="Addon options">${glyph("more")}</summary><div class="action-menu">
          ${canUpdate ? `<button class="btn small" data-act="update">${btnLabel}</button>` : ""}
          <button class="btn small" data-act="pin" title="${p.pinned ? "Allow updates again" : "Hold this addon at its current version"}">${p.pinned ? "Allow updates" : "Pin version"}</button>
          <button class="btn small" data-act="ignore" title="${p.ignored ? "Show it again" : "Hide it from the list and stop checking it, e.g. your own addons or ones with no update source"}">${p.ignored ? "Unignore" : "Ignore"}</button>
          <button class="btn small" data-act="remove" title="Delete these folders from AddOns (saved settings in WTF are kept)">Remove</button>
          </div></details>
        </div>
        ${p.note ? `<div class="${noteCls}">${esc(p.note)}</div>` : ""}
        ${notice}
        ${edition}
        ${patch}
        ${deps}
      </div>`;
        })
        .join("")
    : `<div class="empty"><strong>Nothing in this view</strong>Try another filter or clear the search.<br><button class="btn" data-reset-filters>Show all addons</button></div>`;
  const updates = packages.filter((p) => p.status === "update" && !p.ignored).length;
  const errors = packages.filter((p) => p.status === "error" && !p.ignored).length;
  const ignored = packages.filter((p) => p.ignored).length;
  const onCurse = packages.filter((p) => p.status === "curse-update" && !p.ignored).length;
  $("summary").textContent =
    `Showing ${rows.length} of ${packages.length} addon${packages.length === 1 ? "" : "s"}` +
    (updates ? ` · ${updates} update${updates === 1 ? "" : "s"}` : "") +
    (onCurse ? ` · ${onCurse} to get from CurseForge` : "") +
    (errors ? ` · ${errors} error${errors === 1 ? "" : "s"}` : "") +
    (ignored ? ` · ${ignored} ignored` : "");
  setBusy(busy);
}

// The patch-day line: shown only when the game is on a newer Forever patch than
// some installed addons say they support (typically the day a patch lands).
function renderPatchNote() {
  const box = $("patch-note");
  const tracked = packages.filter((p) => !p.ignored && p.forever_interface);
  const behind = tracked.filter(behindPatch);
  $("view-patch").hidden = !behind.length;
  if (!behind.length) {
    box.classList.add("hidden");
    box.textContent = "";
    return;
  }
  const one = behind.length === 1;
  box.innerHTML =
    `Patch ${patchLabel(settings.client_interface)}: ${behind.length} of your ${tracked.length} Forever addons ${one ? "hasn't" : "haven't"} been updated for it yet. ` +
    (activeFilter === "patch" ? "" : `<button class="link" data-patch-view>Show ${one ? "it" : "them"}</button>`) +
    `<br>Until ${one ? "it is" : "they are"}, WoW only loads ${one ? "it" : "them"} if "Load out of date AddOns" is ticked on the AddOns screen at character select.`;
  box.classList.remove("hidden");
}
$("patch-note").addEventListener("click", (e) => {
  if (!e.target.closest("[data-patch-view]")) return;
  activeFilter = "patch";
  $("installed-view").value = "patch";
  renderInstalled();
});

$("installed-filter").addEventListener("input", renderInstalled);
$("show-ignored").addEventListener("change", renderInstalled);
$("installed-view").addEventListener("change", (e) => {
  activeFilter = e.target.value;
  renderInstalled();
});
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") document.querySelectorAll(".more-actions[open]").forEach((menu) => {
    menu.open = false;
    menu.querySelector("summary").focus();
  });
});
// Keep the options menu inside the window, including the last visible row.
$("installed-list").addEventListener("toggle", (e) => {
  const details = e.target;
  if (!details.matches(".more-actions") || !details.open) return;
  document.querySelectorAll(".more-actions[open]").forEach((other) => {
    if (other !== details) other.open = false;
  });
  const menu = details.querySelector(".action-menu");
  const rect = details.getBoundingClientRect();
  const height = menu.offsetHeight;
  menu.style.right = `${Math.max(12, window.innerWidth - rect.right)}px`;
  menu.style.top = `${Math.max(12, rect.bottom + height + 48 > window.innerHeight ? rect.top - height - 6 : rect.bottom + 6)}px`;
}, true);
document.querySelector("main").addEventListener("scroll", () => {
  document.querySelectorAll(".more-actions[open]").forEach((menu) => { menu.open = false; });
});

$("installed-list").addEventListener("click", async (e) => {
  if (e.target.closest("[data-reset-filters]")) {
    $("installed-filter").value = "";
    $("show-ignored").checked = true;
    activeFilter = "all";
    $("installed-view").value = "all";
    renderInstalled();
    return;
  }
  const detailButton = e.target.closest("[data-package-detail]");
  const row = e.target.closest(".item[data-key]");
  if (detailButton || (row && !e.target.closest("button,a,summary,details"))) {
    const p = packages.find((p) => p.key === row.dataset.key);
    if (p) await openDetail(p.catalog_id, p);
    return;
  }
  const btn = e.target.closest("button[data-act]");
  if (!btn || busy) return;
  const key = btn.closest(".item").dataset.key;
  const p = packages.find((x) => x.key === key);
  if (!p) return;
  const act = btn.dataset.act;
  const menu = btn.closest("details");
  if (menu) menu.open = false;
  if (act === "update") await updateOne(p);
  if (act === "dep") {
    const entry = catalog.find((c) => c.id === btn.dataset.id) || { id: btn.dataset.id, name: btn.dataset.id };
    await installCatalog(entry, false);
  }
  if (act === "pin" || act === "ignore") {
    try {
      if (act === "pin") await invoke("set_pin", { key, pinned: !p.pinned });
      else await invoke("set_ignore", { key, ignored: !p.ignored });
      await rescan(true);
    } catch (err) {
      toast(String(err), true);
    }
  }
  if (act === "remove") {
    // AddonForge did not put this one there, so the removal is reversible.
    const bin = settings?.recycle_label || "Recycle Bin";
    const why = p.recorded
      ? `Its files have changed since an older AddonForge installed <b>${esc(p.name)}</b>, or came from somewhere else.`
      : `AddonForge didn't install <b>${esc(p.name)}</b>.`;
    const ok = p.managed
      ? await confirmModal(`<p>Remove <b>${esc(p.name)}</b>?</p><p class="muted">Deletes: ${esc(p.folders.join(", "))}.<br>Your saved settings for it (in WTF) are left alone.</p>`, "Remove")
      : await confirmModal(`<p>${why}</p><p class="muted">Move ${esc(p.folders.join(", "))} to the ${esc(bin)}? Your saved settings for it (in WTF) are kept.</p>`, `Move to ${bin}`);
    if (!ok) return;
    setBusy(true);
    try {
      await invoke("remove_package", { key, recycle: true });
      toast(p.managed ? `Removed ${p.name}` : `Moved ${p.name} to the ${bin}`);
      await rescan(true);
    } catch (err) {
      toast(String(err), true);
    } finally {
      setBusy(false);
    }
  }
});

function explainError(err) {
  const s = String(err);
  if (s.startsWith("SAFETY:")) return s.replace("SAFETY: refused, ", "Refused for safety: ");
  const conflict = s.match(/^cannot replace addon folder (.+?): it belongs to [^\r\n]+?(?: \((pinned|ignored)\))?$/);
  if (conflict?.[2]) return `The ${conflict[1]} addon is ${conflict[2]}, so AddonForge left its folder in place.`;
  if (conflict) return `The ${conflict[1]} folder is treated as a separate addon, so AddonForge left it in place. If you don't need that copy, remove it from the list and try again.`;
  return s;
}

/// bulk: part of Update all, which owns the busy state, asks "install anyway?" itself
/// and shows one summary toast instead of one per addon.
async function updateOne(p, allowNonForever = false, { bulk = false } = {}) {
  if (!bulk) setBusy(true);
  delete p.updateFailed;
  p.status = "checking";
  renderInstalled();
  try {
    const fresh = await invoke("update_package", { key: p.key, allowNonForever });
    const i = packages.findIndex((x) => x.key === p.key);
    if (i >= 0) packages[i] = fresh;
    if (!bulk) {
      // A bundle can take over folders from a retired addon. Refresh the
      // other rows only when their ownership has changed.
      const folders = new Set(fresh.folders.map((f) => f.toLowerCase()));
      if (packages.some((other) => other.key !== fresh.key && other.folders.some((f) => folders.has(f.toLowerCase())))) {
        await rescan(true, [fresh]);
      }
      toast(svfixReminder(`${fresh.name} is now ${fresh.installed_version || "installed"}${leftOut(fresh.skipped)}`));
    }
    return "updated";
  } catch (err) {
    if (String(err) === "NOT_FOREVER") {
      p.status = "update";
      if (bulk) return "notforever";
      renderInstalled();
      setBusy(false);
      const ok = await confirmModal(`<p><b>${esc(p.name)}</b>'s latest release does not list a Forever build.</p><p class="muted">It may still work, or it may error in game. Install it anyway?</p>`, "Install anyway");
      if (ok) return updateOne(p, true);
      return "skipped";
    }
    p.status = "error";
    p.updateFailed = true;
    p.note = explainError(err);
    if (!bulk) toast(`${p.name} failed to update. ${p.note}`, true);
    return "failed";
  } finally {
    if (!bulk) setBusy(false);
    renderInstalled();
  }
}

/// keepStatus: re-scan but keep what the last check found for addons that did
/// not change on disk. resolved: packages an install just returned already
/// checked, which replace their scanned copy.
async function rescan(keepStatus = false, resolved = []) {
  setBusy(true);
  try {
    const fresh = await invoke("scan");
    packages = keepStatus ? mergeStatus(fresh, packages, resolved) : fresh;
    renderInstalled();
    loadIcons("p", packages.map((p) => p.key));
    if (!packages.length) $("guide").open = true; // nothing installed yet: probably new to this
  } catch (err) {
    packages = [];
    renderInstalled();
    $("installed-list").innerHTML = `<div class="empty"><strong>No install selected</strong>${esc(String(err))}<br><button class="btn primary" data-navigate="settings">Choose WoW folder</button></div>`;
  } finally {
    setBusy(false);
  }
}

function mergeStatus(fresh, old, resolved = []) {
  return fresh.map((f) => {
    // A catalogue change can withdraw an updater without changing the files.
    if (f.status === "link-only") return f;
    const r = resolved.find((x) => x && x.key === f.key);
    if (r) return r;
    const o = old.find((x) => x.key === f.key);
    // A changed version means it was installed or replaced since the check:
    // say "Not checked" rather than repeat an answer about the old files.
    if (!o || !(o.remote_version || o.updateFailed) || o.installed_version !== f.installed_version) return f;
    return {
      ...f,
      remote_version: o.remote_version,
      remote_forever: o.remote_forever,
      remote_prerelease: o.remote_prerelease,
      update_available: o.update_available,
      status: o.status,
      note: o.note,
      updateFailed: o.updateFailed,
    };
  });
}

async function checkUpdates() {
  setBusy(true);
  $("btn-check").title = "Checking for updates";
  $("btn-check").setAttribute("aria-label", "Checking for updates");
  $("btn-check").innerHTML = '<span class="spinner"></span> Checking…';
  packages.forEach((p) => {
    if (p.source && p.status !== "no-key" && !p.ignored) p.status = "checking";
  });
  renderInstalled();
  try {
    packages = await invoke("check_updates");
    $("last-checked").textContent = `Checked at ${new Date().toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}`;
    renderInstalled();
    const n = packages.filter((p) => p.status === "update" && !p.ignored && !p.pinned).length;
    toast(checkSummary(packages));
  } catch (err) {
    toast(String(err), true);
  } finally {
    iconButton($("btn-check"), "check-updates", "Check for updates", "Check");
    setBusy(false);
  }
}

const UPDATE_PARALLEL = 4;
async function updateAll() {
  const todo = packages.filter((p) => p.status === "update" && !p.pinned && !p.ignored);
  if (!todo.length) return;
  const counts = { updated: 0, failed: 0, skipped: 0 };
  const failedNames = [];
  const notForever = [];
  const tally = (p, result) => {
    counts[result] += 1;
    if (result === "failed") failedNames.push(p.name);
  };
  // Several at once: downloads overlap, and the backend's addons-folder lock still
  // swaps folders one at a time.
  setBusy(true);
  try {
    const queue = todo.slice();
    const worker = async () => {
      for (let p = queue.shift(); p; p = queue.shift()) {
        const result = (await updateOne(p, false, { bulk: true })) || "failed";
        if (result === "notforever") notForever.push(p);
        else tally(p, result);
      }
    };
    await Promise.all(Array.from({ length: Math.min(UPDATE_PARALLEL, queue.length) }, worker));
  } finally {
    setBusy(false);
  }
  // "Install anyway?" questions come after the batch, one at a time.
  for (const p of notForever) {
    const ok = await confirmModal(`<p><b>${esc(p.name)}</b>'s latest release does not list a Forever build.</p><p class="muted">It may still work, or it may error in game. Install it anyway?</p>`, "Install anyway");
    tally(p, ok ? (await updateOne(p, true, { bulk: true })) || "failed" : "skipped");
  }
  if (counts.updated) await rescan(true);
  const parts = [`${counts.updated} updated`];
  if (counts.failed) {
    const named = failedNames.slice(0, 3).join(", ");
    const remaining = failedNames.length - 3;
    parts.push(`${counts.failed} failed (${named}${remaining > 0 ? ` and ${remaining} more` : ""})`);
  }
  if (counts.skipped) parts.push(`${counts.skipped} skipped`);
  const summary = parts.join(", ");
  toast(counts.updated ? svfixReminder(summary) : summary, counts.failed > 0);
}

// The beta folder is still the managed one and the live client has appeared beside it.
let liveHintPath = null;
async function liveHint() {
  try {
    liveHintPath = await invoke("live_folder_hint");
  } catch (_) {
    liveHintPath = null;
  }
  if (!liveHintPath) return $("livehint").classList.add("hidden");
  $("livehint-text").innerHTML = `WoW: Forever's live game folder was found at <code>${esc(liveHintPath)}</code>. AddonForge is still managing the beta folder.`;
  $("livehint").classList.remove("hidden");
}
$("livehint-go").onclick = async () => {
  if (!liveHintPath) return;
  try {
    const info = await invoke("set_install_path", { path: liveHintPath });
    $("livehint").classList.add("hidden");
    toast(`Managing ${info.label} at ${liveHintPath}. Your addons from the beta folder are not copied; install them again here.`);
    await loadSettings();
    await rescan();
    checkUpdates();
  } catch (err) {
    toast(String(err), true);
  }
};
$("livehint-skip").onclick = async () => {
  $("livehint").classList.add("hidden");
  try { await invoke("dismiss_live_hint", { path: liveHintPath }); } catch (_) {}
};

$("btn-check").onclick = checkUpdates;
$("btn-rescan").onclick = () => rescan();
$("btn-update-all").onclick = updateAll;

// ---------------------------------------------------------------- browse
function browseSort() {
  const [by, order] = ($("browse-sort").value || "name").split("-");
  return { by, descending: order ? order === "desc" : by === "downloads" || by === "updated" };
}

// CurseForge's all-time counts for catalogue entries (memory only, loaded once a
// session). A row shows the bigger of that and its GitHub/WoWInterface count.
let curseCounts = {};
// Link-only catalogue entries: where their CurseForge link goes (the exact
// Forever file, or the file list), from catalog_curse_links.
let curseLinks = {};
function downloadsOf(x) {
  if (x.isCurseRow) return x.downloads ?? null;
  const c = curseCounts[x.id], g = x.downloads;
  if (c == null) return g ?? null;
  return g == null ? c : Math.max(c, g);
}
function downloadSource(e) {
  const c = curseCounts[e.id];
  if (c != null && (e.downloads == null || c >= e.downloads)) return "CurseForge (all game versions)";
  return e.stat_source === "wowi" ? "WoWInterface" : "GitHub";
}
async function loadCurseCounts() {
  try {
    if (settings?.has_curse) curseCounts = (await invoke("catalog_curse_downloads")) || {};
    curseLinks = (await invoke("catalog_curse_links")) || {};
    renderBrowseList();
  } catch (_) {}
}
// "Most downloaded" ranks catalogue and CurseForge rows as one list.
function mergedRanking() {
  return !!settings?.has_curse && browseSort().by === "downloads";
}

function sortedCatalog(rows) {
  const { by, descending } = browseSort();
  const direction = descending ? -1 : 1;
  const source = (e) => installSources(e)[0]?.label || sourceLabel(e);
  return rows.sort((a, b) => {
    if (by === "name") return direction * byAddonName(a, b);
    let compared;
    if (by === "downloads" || by === "updated") {
      const value = (x) => by === "downloads" ? downloadsOf(x) : x.updated_at;
      const missingA = value(a) == null || value(a) === "";
      const missingB = value(b) == null || value(b) === "";
      // Unknown counts/dates stay last in either direction; zero is a known count.
      if (missingA !== missingB) return missingA ? 1 : -1;
      compared = by === "downloads" ? (downloadsOf(a) || 0) - (downloadsOf(b) || 0)
        : String(a.updated_at || "").localeCompare(String(b.updated_at || ""));
    } else {
      const value = (e) => by === "source" ? source(e) : String(e.category || "");
      compared = value(a).localeCompare(value(b), undefined, { sensitivity: "base" });
    }
    return direction * compared || byAddonName(a, b);
  });
}

function renderSortHeadings() {
  const { by, descending } = browseSort();
  document.querySelectorAll(".sort-head").forEach((head) => {
    const active = head.dataset.sort === by;
    const defaultDescending = head.dataset.sort === "downloads";
    const nextDescending = active ? !descending : defaultDescending;
    const describe = (desc) => head.dataset.sort === "downloads" ? (desc ? "highest to lowest" : "lowest to highest") : (desc ? "Z to A" : "A to Z");
    head.classList.toggle("active", active);
    if (active) head.setAttribute("data-direction", descending ? "desc" : "asc");
    else head.removeAttribute("data-direction");
    head.setAttribute("aria-label", `${head.textContent.trim()}${active ? `, ${describe(descending)}` : ""}. Sort ${describe(nextDescending)}.`);
    head.title = `Sort ${describe(nextDescending)}`;
  });
}

// Clicking a column heading sorts by it, through the same Sort control.
document.querySelectorAll(".sort-head").forEach((head) => {
  head.onclick = () => {
    const by = head.dataset.sort;
    const reverse = `${by}-${by === "downloads" ? "asc" : "desc"}`;
    $("browse-sort").value = browseSort().by === by && $("browse-sort").value !== reverse ? reverse : by;
    renderCatalog();
  };
});

// Every place this entry can be installed from, best first. The row shows a
// picker when there is more than one so the user chooses where it comes from.
function installSources(e) {
  const out = [];
  if (e.github) out.push({ kind: "github", label: "GitHub", title: `GitHub \u00b7 ${e.github}`, url: "https://github.com/" + e.github });
  if (e.curse && !e.curse_locked && settings?.has_curse) out.push({ kind: "curse", label: "CurseForge", url: "https://www.curseforge.com/projects/" + e.curse });
  if (e.wowi) out.push({ kind: "wowi", label: "WoWInterface", url: "https://www.wowinterface.com/downloads/info" + e.wowi });
  if (e.tukui) out.push({ kind: "tukui", label: "TukUI", url: "https://www.tukui.org/addons.php?id=" + e.tukui });
  return out;
}

// "owner/repo" or a github.com link typed into the search box.
function githubRepoFrom(text) {
  const t = text.trim();
  let m = t.match(/^(?:https?:\/\/)?(?:www\.)?github\.com\/([\w.-]+)\/([\w.-]+?)(?:\.git)?(?:[\/#?].*)?$/i);
  if (!m) m = t.match(/^([\w.-]+)\/([\w.-]+)$/);
  return m ? `${m[1]}/${m[2]}` : null;
}

function catalogRowHtml(e) {
          const srcs = installSources(e);
          const fv = e.forever === true ? `<span class="badge stamped forever">${mark("forever", "Forever compatible")}</span>` : e.forever === false ? `<span class="badge not-forever">No Forever build</span>` : "";
          const srcCell = srcs.length > 1
            ? `<select class="src-pick" aria-label="Install from">${srcs.map((s) => `<option value="${s.kind}">${esc(s.label)}</option>`).join("")}</select>`
            : srcs.length === 1
              ? `<a href="#" data-url="${esc(srcs[0].url)}">${esc(srcs[0].title || srcs[0].label)}</a>`
              : `<a href="#" data-url="${esc(entryUrl(e) || "#")}">${esc(sourceLabel(e, "CurseForge only"))}</a>`;
          return `<div class="item" data-id="${esc(e.id)}">
            <div class="c-name clickable" data-detail="${esc(e.id)}" title="Details">${iconTile("c", e.id, e.name)}<div class="nm-wrap"><span class="nm">${esc(e.name)}</span><span class="flags">${fv}${e.installed ? ` <span class="badge stamped ok">${mark("check", "installed")}</span>` : ""}</span><div class="sub-line" title="${esc(e.desc || "")}">${esc(e.desc || "")}</div></div></div>
            <div class="c-cat muted">${esc(e.category || "")}</div>
            <div class="c-dl" title="${downloadsOf(e) != null ? esc(downloadsOf(e).toLocaleString() + " downloads, all time, counted on " + downloadSource(e)) : "No download count for this source"}">${downloadsOf(e) != null ? `${glyph("downloads")} <b>${fmtCount(downloadsOf(e))}</b><span class="sr-only"> downloads</span>` : `<span class="muted">\u2014</span>`}${e.updated_at ? `<div class="sub-line">${ago(e.updated_at)}</div>` : ""}</div>
            <div class="c-src">${srcCell}</div>
            <div class="c-act">
              ${srcs.length ? `<button class="btn small glyph-button" data-act="install">${glyph(e.installed ? "refresh" : "install")}${e.installed ? "Reinstall" : "Install"}</button>` : `<span class="badge curse-only">link only</span>`}
            </div>
          </div>`;
}

function renderBrowseList() {
  renderSortHeadings();
  const q = $("browse-filter").value.trim().toLowerCase();
  const type = typeFor($("browse-cat").value);
  const repo = q ? githubRepoFrom($("browse-filter").value) : null;
  // Pasting the releases URL should find the manual link, with no direct install offer.
  const manual = repo && catalog.find((e) => !e.github && !e.curse && !e.wago && !e.wowi && !e.tukui
    && e.url && githubRepoFrom(e.url)?.toLowerCase() === repo.toLowerCase());
  const rows = sortedCatalog(catalog.filter((e) => catalogMatchesType(e, type) && (!q || e === manual || `${e.name} ${e.desc} ${e.category} ${e.github || ""}`.toLowerCase().includes(q))));
  let html;
  if (mergedRanking() && curse.rows.length) {
    // CurseForge pages arrive in download order. A catalogue row that would
    // rank past the last CurseForge row loaded waits for the next page, so the
    // order is right at every point.
    const remote = sortedCatalog([...curse.rows]);
    const { descending } = browseSort();
    const edge = curse.loaded < curse.total ? downloadsOf(remote[remote.length - 1]) : null;
    const shown = edge == null ? rows : rows.filter((e) => {
      const n = downloadsOf(e);
      return n != null && (descending ? n >= edge : n <= edge);
    });
    html = sortedCatalog([...shown, ...remote]).map((x) => (x.isCurseRow ? curseRowHtml(x) : catalogRowHtml(x))).join("");
  } else {
    html = rows.map(catalogRowHtml).join("");
  }
  $("browse-list").innerHTML = html || `<div class="empty${q ? " slim" : ""}">${q ? "Nothing in the catalogue matches." : "Nothing here."}</div>`;
  $("browse-summary").textContent = q || type ? `${rows.length} of ${catalog.length}` : `${catalog.length} in the catalogue${curse.total ? ` \u00b7 ${curse.total.toLocaleString()} more on CurseForge` : ""}`;
  $("gh-offer").classList.toggle("hidden", !repo || !!manual);
  if (repo) $("gh-offer-repo").textContent = repo;
  setBusy(busy);
}

function renderCatalog() {
  renderBrowseList();
  scheduleCurseSearch($("browse-filter").value.trim());
}

async function loadCatalog(refresh) {
  setBusy(true);
  try {
    catalog = await invoke("catalog_list", { refresh });
    renderCatalog();
    loadCurseCounts();
    loadIcons("c", catalog.map((e) => e.id));
    loadBundles();
  } catch (err) {
    toast(String(err), true);
  } finally {
    setBusy(false);
  }
}

$("browse-filter").addEventListener("input", renderCatalog);
$("browse-sort").addEventListener("change", renderCatalog);
$("browse-cat").addEventListener("change", renderCatalog);

// ---------------------------------------------------------------- details window
let detailId = null;
let detailSeq = 0;
let detailEntry = null;
let detailFocus = null;
function sourceLabel(e, curseLabel = "CurseForge") {
  if (e.github) return `GitHub \u00b7 ${e.github}`;
  if (e.wago) return "Wago";
  if (e.wowi) return "WoWInterface";
  if (e.tukui) return "TukUI";
  return e.url && githubRepoFrom(e.url) ? "GitHub" : curseLabel;
}
function entryUrl(e) {
  // Never a link-only addon's CurseForge project page: its main Download
  // button is often the Retail build.
  if (curseLinks[e.id]) return curseLinks[e.id].url;
  return e.url || (e.github ? "https://github.com/" + e.github : e.wago ? "https://addons.wago.io/addons/" + e.wago : e.wowi ? "https://www.wowinterface.com/downloads/info" + e.wowi : e.curse ? "https://www.curseforge.com/projects/" + e.curse : "");
}
async function openDetail(id, installedPackage = null) {
  const entry = catalog.find((x) => x.id === id);
  const e = installedPackage ? { ...entry, id: entry?.id, name: installedPackage.name,
    installed: true, desc: entry?.desc || installedPackage.notes || "",
    url: entryUrl(entry || {}) || installedPackage.source_url || "" } : entry;
  if (!e) return;
  detailFocus = document.activeElement;
  detailEntry = e;
  detailId = id || `package:${installedPackage.key}`;
  const seq = ++detailSeq;
  const iconKey = installedPackage ? "p:" + installedPackage.key : "c:" + id;
  const src = icons.get(iconKey);
  $("detail-icon").innerHTML = src ? `<img src="${src}" alt="">` : esc(e.name.replace(/^[^a-z0-9]+/i, "").charAt(0).toUpperCase() || "?");
  $("detail-icon").dataset.ico = iconKey; // filled in by loadIcons if it arrives later
  $("detail-name").textContent = e.name;
  const bits = [e.category, installedPackage?.source_label || (entry ? sourceLabel(e) : "No update source")].filter(Boolean).map(esc);
  if (installedPackage?.installed_version) bits.push(mark("check", `Installed ${installedPackage.installed_version}`, true));
  if (installedPackage?.remote_version) bits.push(mark("update", `Available ${installedPackage.remote_version}${installedPackage.remote_prerelease ? " (beta)" : ""}`, true));
  if (downloadsOf(e) != null) bits.push(mark("downloads", "Downloads") + " " + esc(fmtCount(downloadsOf(e))));
  if (e.updated_at) bits.push(mark("clock", "Last updated") + " " + esc(ago(e.updated_at)));
  $("detail-meta").innerHTML = bits.join(" · ") +
    (e.forever === true ? ` \u00b7 <span class="badge stamped forever">${mark("forever", "Forever compatible")}</span>` : e.forever === false ? ' \u00b7 <span class="badge not-forever">No Forever build</span>' : "") +
    (e.installed && !installedPackage?.installed_version ? ` \u00b7 <span class="badge stamped ok">${mark("check", "installed")}</span>` : "");
  $("detail-desc").textContent = e.desc || "";
  const localInfo = installedPackage ? `<div class="muted">Folders: ${installedPackage.folders.map(esc).join(", ")}</div>` : "";
  // GitHub addons show their README and release notes; CurseForge ones their
  // summary and the newest Forever file's changelog (read live, never stored).
  const curseId = e.github ? null : (e.curse || installedPackage?.curse_id || null);
  const fetchCurse = !!(curseId && settings?.has_curse);
  const loading = e.github ? "Reading its README" : fetchCurse ? "Reading its changelog" : "";
  $("detail-body").innerHTML = localInfo + (loading ? `<div class="muted"><span class="spinner"></span> ${loading}\u2026</div>` : "");
  const canInstall = e.github || e.wowi || e.tukui || (e.curse && !e.curse_locked && settings?.has_curse);
  $("detail-install").textContent = e.installed ? "Reinstall" : "Install";
  $("detail-install").classList.toggle("hidden", !canInstall);
  $("detail-note").textContent = canInstall ? "" : installedPackage ? "Manage this addon from its row menu." : "Not installable from here: get it from its page.";
  $("detail-open").classList.toggle("hidden", !entryUrl(e));
  $("detail").classList.remove("hidden");
  $("detail-close").focus();
  if (!e.github && !fetchCurse) return;
  let d = null;
  try {
    d = await invoke("addon_details", { id: id || "", curse: curseId });
  } catch (_) {}
  if (seq !== detailSeq || !detailId) return;
  const parts = [localInfo];
  if (d?.image) parts.push(`<img class="shot" src="${d.image}" alt="Screenshot from the addon's README">`);
  if (d?.changelog) parts.push(`<div class="notes first"><div class="notes-title">What's new${d.changelog_version ? " in " + esc(d.changelog_version) : ""}</div><pre>${esc(d.changelog)}</pre></div>`);
  if (d?.summary) parts.push(`<div class="readme">${esc(d.summary)}</div>`);
  if (!d?.image && !d?.summary && !d?.changelog) parts.push(`<div class="muted">${e.github ? "No README to show" : "No changelog to show"}. Its page has the details.</div>`);
  $("detail-body").innerHTML = parts.join("");
}
function closeDetail() {
  $("detail").classList.add("hidden");
  detailId = null;
  detailEntry = null;
  ++detailSeq;
  detailFocus?.focus();
}
$("detail-close").onclick = closeDetail;
$("detail").addEventListener("click", (e) => { if (e.target === $("detail")) closeDetail(); });
document.addEventListener("keydown", (e) => { if (e.key === "Escape" && detailId) closeDetail(); });
$("detail-open").onclick = () => { const e = detailEntry; if (e) openUrl(entryUrl(e)); };
$("detail-install").onclick = async () => {
  const e = detailEntry;
  if (!e || busy) return;
  closeDetail();
  await installCatalog(e, false);
  renderBundles();
};

// ---------------------------------------------------------------- the CurseForge part of the list
// Fed by the same search box, sort and type filter as the catalogue. Projects
// already in the catalogue are left out (their catalogue row is the better
// one). Fifty at a time, one request per page, nothing kept on disk.
const TYPES = [
  { id: "actionbars", label: "Action bars", cats: ["Action bars"], curse: 1018 },
  { id: "auction", label: "Auction house", cats: ["Auction house"], curse: 1002 },
  { id: "bags", label: "Bags & items", cats: ["Bags", "Items", "Loot"], curse: 1009 },
  { id: "bosses", label: "Boss encounters", cats: ["Bosses"], curse: 1014 },
  { id: "buffs", label: "Buffs & debuffs", cats: ["Buffs"], curse: 1005 },
  { id: "chat", label: "Chat & social", cats: ["Chat", "Social", "Group"], curse: 1001 },
  { id: "class", label: "Class", cats: ["Class"], curse: 1020 },
  { id: "combat", label: "Combat", cats: ["Combat", "Nameplates"], curse: 1019 },
  { id: "collections", label: "Achievements & collections", cats: ["Collections", "Fun"], curse: 1067 },
  { id: "map", label: "Map & minimap", cats: ["Minimap", "World"], curse: 1011 },
  { id: "professions", label: "Professions", cats: ["Professions"], curse: 1015 },
  { id: "pvp", label: "PvP", cats: ["PvP"], curse: 1004 },
  { id: "quests", label: "Quests & leveling", cats: ["Quests", "Leveling", "Reputation"], curse: 1013 },
  { id: "tooltips", label: "Tooltips", cats: ["Tooltips"], curse: 1055 },
  { id: "ui", label: "UI", cats: ["UI"], curse: 1039 },
  { id: "unitframes", label: "Unit frames", cats: ["Unit frames"], curse: 1016 },
  { id: "utility", label: "Utility", cats: ["Utility", "Dev"], curse: 1017 },
];
$("browse-cat").innerHTML = '<option value="">All types</option>' + TYPES.map((t) => `<option value="${t.id}">${esc(t.label)}</option>`).join("");
function typeFor(id) {
  return TYPES.find((t) => t.id === id) || null;
}
function catalogMatchesType(e, t) {
  return !t || t.cats.some((c) => c.toLowerCase() === String(e.category || "").toLowerCase());
}

const curse = { key: "", query: "", rows: [], total: 0, loaded: 0, loading: false, seq: 0, timer: null };
function curseParams() {
  const q = $("browse-filter").value.trim();
  const type = typeFor($("browse-cat").value);
  const { by, descending } = browseSort();
  // Category names are ordered locally; remote rows all share the same source.
  // Keep their server pagination alphabetical for these local sorts.
  const localOrder = by === "category" || by === "source";
  const field = localOrder ? "name" : by;
  const reversed = !localOrder && descending !== (field === "downloads" || field === "updated");
  const sort = reversed ? `${field}-${descending ? "desc" : "asc"}` : field;
  return { query: q, sort, category: type ? type.curse : null, key: `${q}|${$("browse-sort").value || "name"}|${type ? type.id : ""}` };
}

function curseRowHtml(r) {
  const act = r.installed ? `<span class="badge stamped ok">${mark("check", "installed")}</span>`
    : r.installable ? `<button class="btn small glyph-button" data-act="curse-install">${glyph("install")}Install</button>`
    : `<span class="badge curse-only" title="The author only distributes this through CurseForge's own app; the link downloads its Forever file from CurseForge">link only</span>`;
  return `<div class="item" data-id="${r.id}">
        <div class="c-name">${iconTile("cf", String(r.id), r.name)}<div class="nm-wrap"><a class="nm" href="#" data-url="${esc(r.url)}">${esc(r.name)}</a><div class="sub-line" title="${esc(r.summary)}">${esc(r.summary)}</div></div></div>
        <div class="c-cat muted">${esc(r.category || "")}</div>
        <div class="c-dl" title="${esc((r.downloads || 0).toLocaleString() + " downloads, all time, counted on CurseForge (all game versions)")}">${glyph("downloads")} <b>${fmtCount(r.downloads)}</b><span class="sr-only"> downloads</span></div>
        <div class="c-src"><a href="#" data-url="${esc(r.url)}">CurseForge</a></div>
        <div class="c-act">${act}</div>
      </div>`;
}

function renderCurseRows() {
  const box = $("curse-results");
  if (!settings?.has_curse) return box.classList.add("hidden");
  // Updated dates are not present on these rows; keep the API's date order.
  const rows = browseSort().by === "updated" ? curse.rows : sortedCatalog([...curse.rows]);
  const merged = mergedRanking();
  $("curse-list").innerHTML = merged ? "" : rows.map(curseRowHtml).join("");
  if (merged) renderBrowseList();
  const more = curse.loaded < curse.total;
  $("btn-curse-more").classList.toggle("hidden", !more || curse.loading);
  $("curse-status").textContent = curse.loading
    ? "Loading from CurseForge\u2026"
    : !curse.rows.length && curse.query
      ? `Nothing on CurseForge for "${curse.query}".`
      : more
        ? `${curse.rows.length.toLocaleString()} of ${curse.total.toLocaleString()} from CurseForge`
        : "";
  if (!curse.loading && curse.rows.length && browseSort().by === "category") {
    $("curse-status").textContent = [$("curse-status").textContent, "Category order applies to shown results"].filter(Boolean).join(" · ");
  }
  box.classList.toggle("hidden", !curse.rows.length && !curse.loading && !curse.query);
  setBusy(busy);
}

// Load the first page for the current box/sort/type, or the next page.
async function loadCurse(more = false) {
  if (!settings?.has_curse) return;
  const p = curseParams();
  if (p.query.length === 1 || githubRepoFrom(p.query)) {
    curse.seq++;
    Object.assign(curse, { key: "", query: p.query, rows: [], total: 0, loaded: 0, loading: false });
    return renderCurseRows();
  }
  if (!more) {
    if (p.key === curse.key) return;
    Object.assign(curse, { key: p.key, query: p.query, rows: [], total: 0, loaded: 0 });
  }
  const seq = ++curse.seq;
  curse.loading = true;
  renderCurseRows();
  try {
    const r = await invoke("curse_search", { query: p.query, sort: p.sort, category: p.category, index: curse.loaded });
    if (seq !== curse.seq) return;
    curse.loaded += r.rows.length;
    curse.total = r.total || 0;
    const have = new Set(curse.rows.map((x) => x.id));
    for (const x of r.rows) if (x.catalog_id && x.downloads != null) curseCounts[x.catalog_id] = x.downloads;
    curse.rows.push(...r.rows.filter((x) => !x.catalog_id && !have.has(x.id)).map((x) => ({ ...x, isCurseRow: true })));
    if (!r.rows.length) curse.total = curse.loaded; // CurseForge ran out early
  } catch (err) {
    if (seq !== curse.seq) return;
    curse.key = "";
    toast(String(err), true);
  } finally {
    if (seq === curse.seq) {
      curse.loading = false;
      renderCurseRows();
      renderCatalogSummary();
    }
  }
}
function renderCatalogSummary() {
  const q = $("browse-filter").value.trim();
  const type = typeFor($("browse-cat").value);
  if (!q && !type) $("browse-summary").textContent = `${catalog.length} in the catalogue${curse.total ? ` \u00b7 ${curse.total.toLocaleString()} more on CurseForge` : ""}`;
}

// Typing waits half a second; sort and type changes go at once.
function scheduleCurseSearch(q) {
  clearTimeout(curse.timer);
  if (!settings?.has_curse) return;
  const p = curseParams();
  if (p.key === curse.key) return;
  if (q && p.query !== curse.query) curse.timer = setTimeout(() => loadCurse(false), 450);
  else loadCurse(false);
}
$("btn-curse-more").onclick = () => loadCurse(true);
$("browse-filter").addEventListener("keydown", (e) => {
  if (e.key !== "Enter") return;
  if (githubRepoFrom($("browse-filter").value.trim())) return installGithub(false);
  clearTimeout(curse.timer);
  loadCurse(false);
});
async function onCurseInstallClick(e) {
  const btn = e.target.closest("button[data-act=curse-install]");
  if (!btn || busy) return;
  const id = Number(btn.closest(".item").dataset.id);
  const row = curse.rows.find((r) => r.id === id);
  if (!row) return;
  setBusy(true);
  btn.innerHTML = '<span class="spinner"></span> Installing';
  try {
    const p = await invoke("install_curse", { id, allowNonForever: false });
    toast(svfixReminder(`Installed ${p.name} ${p.installed_version || ""}${leftOut(p.skipped)}`));
    row.installed = true;
    renderCurseRows();
    await rescan(true, [p]);
    renderCatalog();
  } catch (err) {
    if (String(err) === "NOT_FOREVER") {
      setBusy(false);
      const ok = await confirmModal(`<p><b>${esc(row.name)}</b>'s latest release does not list a Forever build.</p><p class="muted">Install it anyway?</p>`, "Install anyway");
      let p = null;
      if (ok) { try { p = await invoke("install_curse", { id, allowNonForever: true }); row.installed = true; } catch (e2) { toast(explainError(e2), true); } }
      renderCurseRows();
      await rescan(true, [p]);
      return;
    }
    toast(explainError(err), true);
    btn.innerHTML = glyph("install") + "Install";
  } finally {
    setBusy(false);
  }
}
$("curse-list").addEventListener("click", onCurseInstallClick);
$("browse-list").addEventListener("click", onCurseInstallClick);

// ---------------------------------------------------------------- starter packs
async function loadBundles() {
  try {
    bundles = (await invoke("bundles")) || [];
  } catch (_) {
    bundles = [];
  }
  renderBundles();
}

function renderBundles() {
  const box = $("bundle-list");
  if (!bundles.length) {
    box.innerHTML = "";
    return;
  }
  box.innerHTML = bundles
    .map((b) => {
      const todo = b.addons.filter((a) => a.installable && !a.installed);
      const chips = b.addons
        .map((a) => {
          const state = a.installed ? "have" : a.installable ? "todo" : a.needs_key ? "key" : "link";
          const tip = a.installed ? "Installed" : a.installable ? a.desc : a.needs_key ? "Needs a Wago key (Settings)" : "Link only, not installable from here";
          return `<button class="chip ${state}" data-detail="${esc(a.id)}" title="${esc(tip)}">${iconTile("c", a.id, a.name)}${esc(a.name)}${a.installed ? " \u2713" : ""}</button>`;
        })
        .join("");
      const label = todo.length ? `Install all (${todo.length})` : b.addons.some((a) => a.installed) ? "Installed" : "Nothing to install";
      return `<div class="bundle" data-bundle="${esc(b.id)}">
        <div class="bundle-head"><span class="bundle-name">${esc(b.name)}</span><span class="grow"></span>
          <button class="btn small ${todo.length ? "primary" : ""}" data-act="bundle" ${todo.length ? "" : "disabled"}>${label}</button></div>
        <div class="bundle-desc">${esc(b.desc)}</div>
        <div class="chips">${chips}</div>
        ${b.note ? `<div class="bundle-note">${esc(b.note)}</div>` : ""}
      </div>`;
    })
    .join("");
  setBusy(busy);
}

$("bundle-list").addEventListener("click", async (e) => {
  const d = e.target.closest("[data-detail]");
  if (d) return openDetail(d.dataset.detail);
  const btn = e.target.closest("button[data-act=bundle]");
  if (!btn || busy) return;
  const b = bundles.find((x) => x.id === btn.closest(".bundle").dataset.bundle);
  if (!b) return;
  const todo = b.addons.filter((a) => a.installable && !a.installed);
  setBusy(true);
  let done = 0;
  const skipped = [];
  const got = [];
  for (const a of todo) {
    btn.innerHTML = `<span class="spinner"></span> ${done + skipped.length + 1} / ${todo.length}: ${esc(a.name)}`;
    try {
      got.push(await invoke("install_catalog", { id: a.id, allowNonForever: false }));
      a.installed = true;
      const row = catalog.find((c) => c.id === a.id);
      if (row) row.installed = true;
      done++;
    } catch (err) {
      skipped.push(String(err) === "NOT_FOREVER" ? `${a.name} (no Forever build)` : `${a.name}: ${explainError(err)}`);
    }
  }
  setBusy(false);
  toast(skipped.length ? `Installed ${done} of ${todo.length}. Skipped ${skipped.join("; ")}` : `Installed ${done} addon${done === 1 ? "" : "s"} from ${b.name}`, skipped.length > 0);
  renderBundles();
  renderCatalog();
  await rescan(true, got);
});
$("btn-catalog-refresh").onclick = () => loadCatalog(true);
$("browse-list").addEventListener("click", async (e) => {
  const d = e.target.closest("[data-detail]");
  if (d && !e.target.closest("a")) return openDetail(d.dataset.detail);
  const btn = e.target.closest("button[data-act=install]");
  if (!btn || busy) return;
  const item = btn.closest(".item");
  const entry = catalog.find((x) => x.id === item.dataset.id);
  await installCatalog(entry, false, item.querySelector(".src-pick")?.value || null);
});

async function installCatalog(entry, allowNonForever, source = null) {
  setBusy(true);
  btnState(entry.id, true);
  try {
    const p = await invoke("install_catalog", { id: entry.id, allowNonForever, source });
    toast(svfixReminder(`Installed ${p.name} ${p.installed_version || ""}${leftOut(p.skipped)}`));
    entry.installed = true;
    for (const b of bundles) for (const a of b.addons) if (a.id === entry.id) a.installed = true;
    renderBundles();
    renderCatalog();
    await rescan(true, [p]);
  } catch (err) {
    if (String(err) === "NOT_FOREVER") {
      setBusy(false);
      btnState(entry.id, false);
      const ok = await confirmModal(`<p><b>${esc(entry.name)}</b>'s latest release does not list a Forever build.</p><p class="muted">Install it anyway?</p>`, "Install anyway");
      if (ok) return installCatalog(entry, true, source);
      return;
    }
    toast(explainError(err), true);
  } finally {
    setBusy(false);
    btnState(entry.id, false);
  }
}
function btnState(id, working) {
  const b = document.querySelector(`.item[data-id="${CSS.escape(id)}"] button[data-act=install]`);
  if (b) b.innerHTML = working ? '<span class="spinner"></span> Installing' : b.textContent.trim().replace(/^Installing$/, "Install");
}

async function installGithub(allowNonForever = false) {
  const repo = githubRepoFrom($("browse-filter").value);
  if (!repo) return toast("Type a GitHub repo as owner/name or paste its link", true);
  setBusy(true);
  const btn = $("btn-gh-install");
  btn.innerHTML = '<span class="spinner"></span> Installing';
  try {
    const p = await invoke("install_github", { repo, allowNonForever });
    toast(svfixReminder(`Installed ${p.name} ${p.installed_version || ""}${leftOut(p.skipped)}`));
    $("browse-filter").value = "";
    await rescan(true, [p]);
    loadCatalog(false);
  } catch (err) {
    if (String(err) === "NOT_FOREVER") {
      setBusy(false);
      btn.textContent = "Install";
      const ok = await confirmModal(`<p>The latest release of <b>${esc(repo)}</b> does not list a Forever build.</p><p class="muted">Install it anyway?</p>`, "Install anyway");
      if (ok) return installGithub(true);
      return;
    }
    toast(explainError(err), true);
  } finally {
    setBusy(false);
    btn.textContent = "Install";
  }
}
$("btn-gh-install").onclick = () => installGithub(false);

// ---------------------------------------------------------------- settings
async function loadSettings() {
  try {
    settings = await invoke("get_settings");
  } catch (err) {
    toast(String(err), true);
    return;
  }
  $("version").textContent = "v" + settings.version + (settings.build ? " build " + settings.build : " (dev)");
  $("state-file").textContent = settings.state_file;
  $("install-path").value = settings.install_path || "";
  $("pref-prerelease").checked = !!settings.allow_prerelease;
  $("pref-autoupdate").checked = !!settings.auto_update;
  $("pref-autobackup").checked = !!settings.backup_before_update;
  $("catalog-info").textContent = settings.catalog_count
    ? `${settings.catalog_count} addons · ${settings.catalog_source === "remote" ? "latest from GitHub" : settings.catalog_source === "bundled (GitHub copy not signed)" ? "built-in copy (GitHub copy failed its signature check)" : settings.catalog_source === "bundled (newer)" ? "built-in copy (newer than GitHub's)" : "built-in copy (GitHub copy unreachable)"}${settings.catalog_updated ? " · " + settings.catalog_updated : ""}`
    : "not loaded yet";
  $("install-line").textContent = settings.install
    ? "Game folder connected"
    : "No game folder selected — choose one in Settings";
  $("install-line").classList.toggle("connected", !!settings.install);
  $("svfix-note").classList.toggle("hidden", !settings.svfix);
  $("browse-filter").placeholder = settings.has_curse ? "Search addons, or type owner/repo from GitHub" : "Search the catalogue, or type owner/repo from GitHub";
  $("footer-open-folder").disabled = !settings.install;
}

async function detect() {
  $("detected").innerHTML = `<span class="muted"><span class="spinner"></span> Scanning drives…</span>`;
  try {
    const found = await invoke("find_installs");
    if (!found.length) {
      $("detected").innerHTML = `<span class="muted">Nothing found in the usual places. Use Browse… to pick the <code>_forever_</code> folder yourself.</span>`;
      return;
    }
    $("detected").innerHTML = found
      .map((i) => `<button class="btn ${i.flavor}" data-path="${esc(i.path)}" ${i.flavor !== "forever" ? 'title="Not supported yet: only WoW: Forever for now"' : ""}>${esc(i.label)} <code>${esc(i.path)}</code></button>`)
      .join("");
    await loadSettings();
    if (settings.install_path) rescan();
  } catch (err) {
    $("detected").innerHTML = `<span class="muted">${esc(String(err))}</span>`;
  }
}
$("detected").addEventListener("click", async (e) => {
  const b = e.target.closest("button[data-path]");
  if (!b) return;
  $("install-path").value = b.dataset.path;
  await savePath();
});

async function savePath() {
  const path = $("install-path").value.trim();
  if (!path) return toast("Enter a folder first", true);
  try {
    const info = await invoke("set_install_path", { path });
    toast(`Managing ${info.label}`);
    await loadSettings();
    await rescan();
  } catch (err) {
    toast(String(err), true);
  }
}

$("btn-detect").onclick = detect;
$("btn-save-path").onclick = savePath;
$("btn-pick").onclick = async () => {
  try {
    const dir = await T.dialog.open({ directory: true, multiple: false, title: "Pick the WoW product folder (e.g. _forever_)" });
    if (dir) {
      $("install-path").value = dir;
      await savePath();
    }
  } catch (err) {
    toast(String(err), true);
  }
};
$("footer-open-folder").onclick = () => $("btn-open-folder").click();
$("btn-open-folder").onclick = () => invoke("open_addons_folder").catch((e) => toast(String(e), true));
$("btn-open-log").onclick = () => invoke("open_log").catch((e) => toast(String(e), true));

async function savePreference(id, field, argument) {
  const input = $(id);
  const previous = !!settings?.[field];
  const value = input.checked;
  input.disabled = true;
  try {
    await invoke("set_prefs", { [argument]: value });
    if (settings) settings[field] = value;
    input.checked = value;
  } catch (err) {
    input.checked = previous;
    toast(String(err), true);
  } finally {
    input.disabled = false;
  }
}
$("pref-autoupdate").onchange = () => savePreference("pref-autoupdate", "auto_update", "autoUpdate");
$("pref-prerelease").onchange = () => savePreference("pref-prerelease", "allow_prerelease", "allowPrerelease");
$("pref-autobackup").onchange = () => savePreference("pref-autobackup", "backup_before_update", "backupBeforeUpdate");

$("btn-backup-wtf").onclick = async () => {
  if (busy) return;
  const btn = $("btn-backup-wtf");
  const label = btn.textContent;
  setBusy(true);
  btn.disabled = true;
  btn.textContent = "Backing up…";
  try {
    const backup = await invoke("backup_wtf");
    toast(`Backed up ${backup.files} file${backup.files === 1 ? "" : "s"} to ${backup.path}`);
  } catch (err) {
    toast(String(err), true);
  } finally {
    btn.textContent = label;
    setBusy(false);
    btn.disabled = false;
  }
};
$("btn-open-backups").onclick = () => invoke("open_backups_folder").catch((e) => toast(String(e), true));
// ---------------------------------------------------------------- export / import
$("btn-export").onclick = async () => {
  try {
    const path = await T.dialog.save({ title: "Export addon list", defaultPath: "addonforge-list.json", filters: [{ name: "AddonForge list", extensions: ["json"] }] });
    if (!path) return;
    const n = await invoke("export_list", { path });
    toast(`Exported ${n} addon${n === 1 ? "" : "s"}`);
  } catch (err) {
    toast(String(err), true);
  }
};

$("btn-import").onclick = async () => {
  try {
    const path = await T.dialog.open({ title: "Import addon list", multiple: false, filters: [{ name: "AddonForge list", extensions: ["json"] }] });
    if (!path) return;
    const plan = await invoke("import_list", { path });
    renderImportPlan(plan);
  } catch (err) {
    toast(String(err), true);
  }
};

$("btn-share-copy").onclick = async () => {
  try {
    const share = await invoke("share_code");
    await navigator.clipboard.writeText(share.link);
    toast(`Share link for ${share.count} addon${share.count === 1 ? "" : "s"} copied. Anyone can open it to see the list; pasting it into AddonForge shows it before anything installs.`);
  } catch (err) {
    toast(String(err), true);
  }
};

async function openShareCode() {
  const code = $("share-input").value.trim();
  if (!code) {
    toast("Paste a share link or code first", true);
    return;
  }
  try {
    renderImportPlan(await invoke("import_code", { code }));
  } catch (err) {
    toast(String(err), true);
  }
}
$("btn-share-open").onclick = openShareCode;
$("share-input").addEventListener("keydown", (e) => {
  if (e.key === "Enter") openShareCode();
});

function renderImportPlan(plan) {
  const box = $("import-plan");
  const todo = plan.filter((r) => r.installable && !r.installed);
  box.classList.remove("hidden");
  box.innerHTML =
    `<div class="muted">${plan.length} in the list · ${plan.filter((r) => r.installed).length} already installed · ${todo.length} to install · ${plan.filter((r) => !r.installable && !r.installed).length} can't be installed automatically</div>` +
    `<ul class="plan">` +
    plan
      .map((r) => `<li class="${r.installed ? "have" : r.installable ? "todo" : "skip"}">${esc(r.name)} <span class="muted">${esc(r.installed ? "installed" : r.installable ? r.source.kind + " · " + r.source.id : r.why)}</span></li>`)
      .join("") +
    `</ul>` +
    (todo.length ? `<button id="btn-import-go" class="btn primary">Install ${todo.length} missing</button>` : "");
  const go = $("btn-import-go");
  if (go)
    go.onclick = async () => {
      setBusy(true);
      let done = 0;
      const got = [];
      for (const r of todo) {
        go.innerHTML = `<span class="spinner"></span> ${done + 1} / ${todo.length}: ${esc(r.name)}`;
        try {
          got.push(await invoke("install_source", { source: r.source, key: r.key, allowNonForever: true }));
          done++;
        } catch (err) {
          toast(`${r.name}: ${explainError(err)}`, true);
        }
      }
      setBusy(false);
      toast(`Imported ${done} of ${todo.length}`);
      box.classList.add("hidden");
      await rescan(true, got);
      document.querySelector('.tab[data-tab="installed"]').click();
    };
}

// ---------------------------------------------------------------- report a problem
let diagText = "";
async function diag() {
  diagText = await invoke("diagnostics");
  $("diag").textContent = diagText;
  $("diag").classList.remove("hidden");
  return diagText;
}
$("btn-copy-diag").onclick = async () => {
  try {
    await diag();
    toast((await copyText(diagText)) ? "Diagnostics copied" : "Couldn't copy, select the text below instead");
  } catch (err) {
    toast(String(err), true);
  }
};
$("btn-report-gh").onclick = async () => {
  try {
    const d = await diag();
    const body = "**What happened?**\n\n(describe it here)\n\n**Diagnostics**\n```\n" + d.slice(0, 5000) + "\n```";
    const url = `${settings.repo_url}/issues/new?title=${encodeURIComponent("Problem: ")}&body=${encodeURIComponent(body)}`;
    if (url.length > 7500) {
      await copyText(d);
      toast("Diagnostics copied, paste them into the issue");
      openUrl(`${settings.repo_url}/issues/new?title=${encodeURIComponent("Problem: ")}`);
    } else openUrl(url);
  } catch (err) {
    toast(String(err), true);
  }
};
$("btn-report-mail").onclick = async () => {
  try {
    const d = await diag();
    await copyText(d);
    const body = "What happened?\n\n(describe it here)\n\nDiagnostics (also copied to your clipboard, paste if missing):\n\n" + d.slice(0, 1500);
    openUrl(`mailto:${settings.support_email}?subject=${encodeURIComponent("AddonForge problem")}&body=${encodeURIComponent(body)}`);
  } catch (err) {
    toast(String(err), true);
  }
};

// ---------------------------------------------------------------- self-update
async function checkSelf(manual = false) {
  try {
    selfUpdate = await invoke("check_self_update");
  } catch (err) {
    if (manual) toast(String(err), true);
    return;
  }
  if (selfUpdate.available && selfUpdate.latest) {
    const l = selfUpdate.latest;
    $("selfupdate-text").innerHTML = `A new version of AddonForge is available (<b>v${esc(l.version)}</b> build ${esc(l.build)}). Please update to the latest.`;
    $("selfupdate").classList.remove("hidden");
  } else {
    $("selfupdate").classList.add("hidden");
    if (manual) toast(selfUpdate.error ? `Couldn't check: ${selfUpdate.error}` : "AddonForge is up to date");
  }
}
$("btn-selfcheck").onclick = () => checkSelf(true);
$("selfupdate-skip").onclick = async () => {
  await invoke("skip_self_update", { tag: selfUpdate.tag }).catch(() => {});
  $("selfupdate").classList.add("hidden");
};
$("selfupdate-go").onclick = async () => {
  const go = $("selfupdate-go");
  go.innerHTML = '<span class="spinner"></span> Downloading';
  go.disabled = true;
  try {
    if ((await invoke("apply_self_update")) === "browser") {
      $("selfupdate-text").textContent = "Opened the download page in your browser.";
      go.textContent = "Update now";
      go.disabled = false;
      return;
    }
    $("selfupdate-text").textContent = "Downloaded. Restarting into the new version…";
  } catch (err) {
    toast(String(err), true);
    go.textContent = "Update now";
    go.disabled = false;
  }
};

// Local ZIPs still require confirmation, including when dropped onto the window.
// Several can be chosen at once: every one is previewed first, one question
// covers them all, then they install in turn.
async function importZips(paths) {
  if (busy || !paths.length) return;
  setBusy(true);
  try {
    const previews = [];
    for (const path of paths) previews.push({ path, ...(await invoke("preview_zip", { path })) });
    const clash = zipClash(previews);
    if (clash) return toast(`${clash.a} and ${clash.b} both contain ${clash.folder}. Install them one at a time.`, true);
    const many = previews.length > 1;
    const list = previews
      .map(({ path, plan }) => {
        const rows = plan.folders.map(([name, exists]) => `<li><b>${esc(name)}</b>: ${exists ? "replace installed folder" : "install new folder"}</li>`).join("");
        return (many ? `<p class="muted">${esc(fileName(path))}</p>` : "") + `<ul>${rows}</ul>`;
      })
      .join("");
    const warning = wrongEditionWarning(previews);
    const scripts = previews.flatMap((p) => (p.plan && p.plan.skipped) || []);
    const skippedNote = scripts.length
      ? `<p class="muted">Left out: ${scripts.map(esc).join(", ")}. ${scripts.length === 1 ? "It's a script" : "They're scripts"} WoW never loads, so AddonForge doesn't install ${scripts.length === 1 ? "it" : "them"}.</p>`
      : "";
    const label = warning ? "Install anyway" : many ? `Install ${previews.length} ZIPs` : "Install ZIP";
    const ok = await confirmModal(`${warning}<p>Install ${many ? `these ${previews.length} downloaded ZIPs` : "this downloaded ZIP"} into your selected WoW installation?</p>${list}${skippedNote}<p class="muted">Close WoW first. Saved settings in WTF and your downloaded ${many ? "ZIPs are" : "ZIP is"} kept.</p>`, label);
    if (!ok) return;
    const failed = [];
    for (const { path, install, plan } of previews) {
      try { await invoke("install_zip", { path, install, plan }); }
      catch (e) { failed.push(`${fileName(path)}: ${e}`); }
    }
    await rescan(true);
    const done = previews.length - failed.length;
    if (failed.length) toast(`Installed ${done} of ${previews.length}. ${failed.join("; ")}`, true);
    else toast(svfixReminder(many ? `${done} ZIPs installed` : "ZIP installed"));
  } catch (e) { toast(String(e), true); }
  finally { setBusy(false); }
}
// Folders whose TOCs list only other games' versions (a Retail zip for a
// Forever install): WoW marks them Incompatible, so say so before installing.
function wrongEditionWarning(previews) {
  const wrong = previews.flatMap((p) => (p.wrong_edition || []).map((w) => ({ ...w, game: p.game })));
  if (!wrong.length) return "";
  const game = wrong[0].game || "this game";
  const rows = wrong.map((w) => `<li><b>${esc(w.folder)}</b>: made for ${esc((w.made_for || []).join(", ") || "another game")}</li>`).join("");
  return `<div class="zip-warning" role="alert"><p><b>${wrong.length === 1 ? "This isn't" : "These aren't"} for ${esc(game)}.</b> WoW will list ${wrong.length === 1 ? "it" : "them"} as Incompatible and won't load ${wrong.length === 1 ? "it" : "them"}.</p><ul>${rows}</ul><p>Get the Forever edition instead. On CurseForge it's the file marked Forever in the Files list, not the main Download button.</p></div>`;
}
// Helper scripts the safety check left out of an install (Skillet ships a .py).
// WoW never loads them; saying so stops anyone thinking a file went missing.
function leftOut(skipped) {
  if (!skipped || !skipped.length) return "";
  const name = String(skipped[0]).split("/").pop();
  return skipped.length === 1
    ? `. Left out ${name}: it's a script WoW never loads`
    : `. Left out ${skipped.length} scripts WoW never loads`;
}
function fileName(path) {
  return String(path).split(/[\\/]/).pop();
}
/// Two ZIPs carrying the same folder would overwrite each other.
function zipClash(previews) {
  const seen = new Map();
  for (const { path, plan } of previews) {
    for (const [name] of plan.folders) {
      const k = name.toLowerCase();
      if (seen.has(k) && seen.get(k) !== path) return { folder: name, a: fileName(seen.get(k)), b: fileName(path) };
      seen.set(k, path);
    }
  }
  return null;
}
$("btn-zip").onclick = async () => {
  if (busy) return;
  try {
    const picked = await T.dialog.open({ title: "Install downloaded ZIPs", multiple: true, filters: [{ name: "Addon ZIP", extensions: ["zip"] }] });
    const paths = picked == null ? [] : [].concat(picked);
    if (paths.length) await importZips(paths);
  } catch (e) { toast(String(e), true); }
};

// ---------------------------------------------------------------- boot
iconButton($("btn-check"), "check-updates", "Check for updates", "Check");
iconButton($("btn-rescan"), "rescan", "Rescan AddOns folder");
iconButton($("btn-zip"), "zip-install", "Install downloaded ZIP", "Install ZIP");
iconButton($("btn-catalog-refresh"), "refresh", "Refresh catalogue");
iconButton($("btn-pick"), "folder", "Browse for WoW folder");
iconButton($("detail-close"), "close", "Close");
iconButton($("btn-share-copy"), "copy", "Copy share link", "Copy link");
iconButton(document.querySelector(".game-settings"), "settings-cog", "WoW: Forever installation settings", "WoW: Forever");
for (const slot of document.querySelectorAll("[data-glyph]")) {
  slot.innerHTML = glyph(slot.dataset.glyph);
}

(async () => {
  await loadSettings();
  if (!settings || !settings.install_path) {
    await detect();
    await loadSettings();
  }
  // The interface is up. Only now does a freshly updated copy count as started,
  // and this comes before any network work, so a slow check cannot run past the update deadline.
  invoke("app_ready").catch(() => {});
  if (settings && settings.install_path) {
    await rescan();
    await checkUpdates();
    if (settings.auto_update) await updateAll();
    liveHint();
  } else {
    document.querySelector('.tab[data-tab="settings"]').click();
  }
  loadCatalog(false);
  checkSelf(false);
  if (settings?.start_tab?.startsWith("search:")) { await loadCatalog(false); document.querySelector(`.tab[data-tab="browse"]`)?.click(); $("browse-filter").value = settings.start_tab.slice(7); renderCatalog(); clearTimeout(curse.timer); loadCurse(false); }
  else if (settings?.start_tab?.startsWith("detail:")) { await loadCatalog(false); document.querySelector(`.tab[data-tab="browse"]`)?.click(); openDetail(settings.start_tab.slice(7)); }
  else if (settings?.start_tab === "guide") { document.querySelector(`.tab[data-tab="start"]`)?.click(); $("guide").open = true; }
  else if (settings?.start_tab) document.querySelector(`.tab[data-tab="${settings.start_tab}"]`)?.click();
  // One-time note on the first launch after an update.
  invoke("whats_new")
    .then((w) => {
      if (!w) return;
      $("modal-no").classList.add("hidden");
      confirmModal(`<p><b>AddonForge v${esc(w.version)} build ${esc(w.build)}</b> is installed. What changed:</p><div class="whatsnew">${esc(w.notes)}</div>`, "OK")
        .finally(() => $("modal-no").classList.remove("hidden"));
    })
    .catch(() => {});
})();

// Native Tauri drag events provide paths without exposing filesystem access to JS.
if (T.webviewWindow?.getCurrentWebviewWindow) {
  T.webviewWindow.getCurrentWebviewWindow().onDragDropEvent(({ payload }) => {
    if (payload.type !== "drop" || busy) return;
    if (!payload.paths.length || !payload.paths.every((x) => /\.zip$/i.test(x))) {
      toast("Drop downloaded addon ZIP files only", true);
      return;
    }
    importZips(payload.paths);
  }).catch((e) => toast(String(e), true));
}
