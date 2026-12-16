# AddonForge: icons over words (audit)

Audit for Chris's standing rule of 16 Dec 2026: Pocket Forge apps use icons instead of words wherever an icon is clearer or tidier. This is the plan only. No UI code changed in this pass. The Codex icon job builds the set and makes the swaps from `design/icon-sweep.json`.

AddonForge is a quiet desktop tool: dense rows, hairlines, brass on charcoal. Most of its words are already short, so this pass is about the things a user scans many times a session: **status, counts, row actions and the toolbar**. Explanations, consent, safety and money text stay as words.

**How to read the tables.** *Proposed* is one of: **icon only** (tooltip + aria-label carry the word), **icon + number** (amounts and counts), **icon + short word** (icon plus a shorter visible word), **icon + word (word stays)** (the icon is added in front, the text is unchanged). Line numbers are against `main` at the time of the audit. *Priority*: P1 = seen every session (toolbar, counts, row status and actions), P2 = regular use, P3 = polish.

**Rules for the swap job**

- Every icon-only control keeps an `aria-label` and a matching `title` tooltip. Every status icon keeps its word in a `.sr-only` span (the class already exists, style.css:287). Colour is never the only signal.
- Build one sprite at `ui/icons/icons.svg` (`<symbol id="i-<id>">`) and use it with `<svg class="i" aria-hidden="true"><use href="icons/icons.svg#i-<id>"/></svg>`. That stays inside the app's Content Security Policy (`'self'` only). Size and colour through CSS classes: the CSP blocks inline `style` attributes.
- `scripts/test-ui.js` matches several wordings (rows marked **TEST-COUPLED**). Keep those strings in the DOM as `.sr-only` text or `aria-label`, or update the test in the same change. If a swap can't keep the tests green, leave it as text.
- Toast icons go on `.toast::before` / `.toast.bad::before`, never inside the toast text.

## Header, tabs and footer

| ID | Where | Current text | Proposed | Icon description | Accessible label | Sizes (px) | Priority |
|---|---|---|---|---|---|---|---|
| `settings-cog` | `ui/index.html:16` | WoW: Forever  Installation settings | icon + short word | Six-tooth gear with chamfered (45-degree cut) teeth and a hollow hub. Forge-workshop gear, not a rounded phone cog. *Note: Keep 'WoW: Forever' as words; the underlined 'Installation settings' becomes a gear.* | Installation settings | 16, 20 | P2 |
| `addon-stack` | `ui/index.html:19` | My addons (tab) | icon + short word | Three stacked flat ingots/plates, slightly offset, top one with a small notch. Stands for 'your addons' as a pile of forged parts. *Note: Tab keeps its word; icon goes before it.* | My addons | 14, 16 | P2 |
| `find` | `ui/index.html:20` | Find addons (tab) | icon + short word | Magnifying glass whose lens holds a small ingot. 'Find an addon', distinct from the plain search glass. | Find addons | 16 | P2 |
| `pack` | `ui/index.html:21` | Starter packs (tab) | icon + short word | Small strapped crate / satchel with a buckle line across the lid. A starter pack is a bundle you carry away. | Starter packs | 16 | P2 |
| `settings-cog` | `ui/index.html:22` | Settings (tab) | icon + short word | Six-tooth gear with chamfered (45-degree cut) teeth and a hollow hub. Forge-workshop gear, not a rounded phone cog. | Settings | 16, 20 | P2 |
| `plug` | `ui/app.js:1216` | Game folder connected (status bar) | icon + short word | Two-prong plug, cable trailing down. Game folder connection. *Note: Replaces the CSS dot (style.css:285). Visible word 'Connected'. The not-connected sentence stays words.* | Game folder connected | 12, 14 | P2 |
| `folder` | `ui/index.html:221` | Open AddOns folder (status bar) | icon only | Plain folder with a tab, closed. *Note: Tooltip = same text.* | Open AddOns folder | 14, 16 | P2 |

## Banners

| ID | Where | Current text | Proposed | Icon description | Accessible label | Sizes (px) | Priority |
|---|---|---|---|---|---|---|---|
| `app-update` | `ui/app.js:1453` | A new version of AddonForge is available (v0.4.3 build 47). Please update to the latest. | icon + short word | The AddonForge anvil silhouette with a short ember arrow rising from its face. Means 'AddonForge itself has a new version', never used for addon updates. *Note: Visible: anvil icon + 'v0.4.3 b47 ready'. Buttons 'Update now' / 'Skip this one' stay words.* | AddonForge update available: version 0.4.3 build 47 | 16, 20 | P2 |
| `spinner` | `ui/app.js:1467` | Downloading (Update now button) | icon + short word | Existing CSS ring spinner (.spinner). Keep it, do not redraw; listed so every 'Checking/Installing/Downloading' state uses it with a screen-reader word. *Note: Keep the word: it restarts the app.* | Downloading AddonForge update | 11, 14 | P3 |

## My addons: toolbar and counts

| ID | Where | Current text | Proposed | Icon description | Accessible label | Sizes (px) | Priority |
|---|---|---|---|---|---|---|---|
| `search` | `ui/style.css:253` | Magnifier drawn as an inline data-URI in CSS | icon only | Plain magnifying glass, handle down-right. Replaces the data-URI glass in the search inputs. *Note: Swap the data-URI for the set's search glyph so it matches.* | (decorative; the inputs already have aria-label) | 16 | P3 |
| `zip-install` | `ui/index.html:44` | Install downloaded ZIP | icon + short word | Archive box with a zipper stripe down the front and a down arrow entering the top. *Note: Visible word 'ZIP'. Tooltip keeps 'Choose a ZIP or drop one onto this window'.* | Install downloaded ZIP | 16 | P1 |
| `rescan` | `ui/index.html:45` | Rescan | icon only | Folder outline with two curved arrows chasing each other around it. 'Read the AddOns folder again'. | Rescan the AddOns folder | 16 | P1 |
| `check-updates` | `ui/index.html:46` | Check for updates | icon + short word | Circular arrow (one open loop) with a small up-chevron in the middle. 'Ask every source if there is something newer'. *Note: Visible word 'Check'.* | Check for updates | 16 | P1 |
| `spinner` | `ui/app.js:530` | Checking… (Check button while busy) | icon only | Existing CSS ring spinner (.spinner). Keep it, do not redraw; listed so every 'Checking/Installing/Downloading' state uses it with a screen-reader word. *Note: Set aria-busy and keep the aria-label; reset at app.js:544.* | Checking for updates | 11, 14 | P1 |
| `update` | `ui/app.js:262` | Update all (3) | icon + number | Ember arrow: a solid upward arrow sitting on a short horizontal bar (the anvil face). The app's signature action icon, drawn in accent brass. *Note: Visible: ember arrow + 'All' + count. TEST-COUPLED: test-ui.js expects 'Update all (1)'; keep that exact string in aria-label so innerHTML still matches.* | Update all (3) | 12, 14, 16 | P1 |
| `addon-stack` | `ui/index.html:50` | 12 addons | icon + number | Three stacked flat ingots/plates, slightly offset, top one with a small notch. Stands for 'your addons' as a pile of forged parts. *Note: Drop the word span (stat-total-word) visually; keep it in sr-only.* | 12 addons installed | 14, 16 | P1 |
| `update` | `ui/index.html:50` | 3 updates available | icon + number | Ember arrow: a solid upward arrow sitting on a short horizontal bar (the anvil face). The app's signature action icon, drawn in accent brass. | 3 updates available | 12, 14, 16 | P1 |
| `update-elsewhere` | `ui/index.html:50` | 2 on CurseForge | icon + number | Upward arrow leaving the top-right corner of a square (external update). Generic, never the CurseForge logo: 'an update exists but you fetch it on its site'. | 2 updates to get from CurseForge | 12, 14, 16 | P1 |
| `attention` | `ui/index.html:51` | 4 need attention | icon + number | Rounded-corner triangle with an exclamation bar and dot. *Note: Could become a button that sets the Needs attention filter (optional).* | 4 addons need attention | 12, 14, 16 | P1 |
| `ignored` | `ui/index.html:53` | Show ignored (checkbox) | icon + short word | Eye outline with a diagonal slash. *Note: Keep the checkbox; visible word 'Ignored'.* | Show ignored addons | 12, 14, 16 | P3 |
| `clock` | `ui/app.js:537` | Not checked yet / Checked at 14:05 | icon + number | Circle with hands at 10 and 12. Times and ages. *Note: Visible: clock + '14:05', or clock + '—' before the first check.* | Last checked at 14:05 (or: Not checked yet) | 12, 14 | P2 |
| `patch` | `ui/app.js:346` | Patch 1.60.2: 3 of your 12 Forever addons haven't been updated for it yet. | icon + short word | Small square tag/sticker with a stitched border and a rising tick: 'game patch'. *Note: Only the first clause gets icon + '1.60.2 · 3 of 12'. The 'Load out of date AddOns' sentence stays words. TEST-COUPLED: test expects /Patch 1\.60\.2: \d+ of your \d+ Forever addons/.* | Patch 1.60.2: 3 of 12 Forever addons not updated yet | 14, 16 | P2 |
| `info` | `ui/index.html:57` | ForeverSVFix is set up on this install… | icon + word (word stays) | Circle with a lower-case i. *Note: Leading icon only; the instruction must stay words.* | (decorative) | 14, 16 | P3 |
| `sort-asc` | `ui/style.css:311` | " ↑" after an active column heading | icon only | Small up chevron (caret). *Note: Same for Find addons headings.* | (heading aria-label already says the direction) | 10, 12 | P3 |
| `sort-desc` | `ui/style.css:312` | " ↓" after an active column heading | icon only | Small down chevron (caret). | (heading aria-label already says the direction) | 10, 12 | P3 |

## My addons: addon rows

| ID | Where | Current text | Proposed | Icon description | Accessible label | Sizes (px) | Priority |
|---|---|---|---|---|---|---|---|
| `check` | `ui/app.js:175` | Up to date | icon only | Single bold check mark, no circle. Replaces the CSS text glyph and the ' ✓' text in chips. *Note: Already a CSS ✓ (style.css:276) next to the word; drop the visible word, keep sr-only text.* | Up to date | 12, 14, 16 | P1 |
| `update` | `ui/app.js:176` | Update available | icon + number | Ember arrow: a solid upward arrow sitting on a short horizontal bar (the anvil face). The app's signature action icon, drawn in accent brass. *Note: Visible: ember arrow + the new version (remote_version) when known, else icon only.* | Update available: 2.3.1 | 12, 14, 16 | P1 |
| `update-elsewhere` | `ui/app.js:177` | Update on CurseForge | icon + short word | Upward arrow leaving the top-right corner of a square (external update). Generic, never the CurseForge logo: 'an update exists but you fetch it on its site'. *Note: Visible word 'CurseForge'. TEST-COUPLED: /Update on CurseForge/ must stay in sr-only text.* | Update on CurseForge | 12, 14, 16 | P1 |
| `error` | `ui/app.js:178` | Update failed / Error | icon + short word | Octagon with an X inside (a stop-plate). Used for failed checks and failed updates. *Note: Visible 'Failed' / 'Error'; the explanation note under the row stays words. TEST-COUPLED: /Update failed/.* | Update failed (or: Error) | 12, 14, 16 | P1 |
| `link-only` | `ui/app.js:179` | CurseForge only | icon + short word | Single chain link with a small arrow out to the upper right. 'You can only open its page; AddonForge cannot download it'. *Note: Visible word 'Link'.* | CurseForge only: open its page to download | 12, 14, 16 | P2 |
| `link-broken` | `ui/app.js:180` | No source | icon only | Two chain links pulled apart with a small gap and two spark ticks. 'No update source'. | No update source | 12, 14 | P2 |
| `key` | `ui/app.js:181` | Needs Wago key | icon + short word | Old-fashioned bit key, bow ring at the left. 'Needs a Wago key'. *Note: Visible word 'Wago'.* | Needs a Wago key | 12, 14 | P2 |
| `not-checked` | `ui/app.js:182` | Not checked | icon only | Dashed hollow circle (open ring of four dashes). 'No answer yet'. | Not checked yet | 12, 14 | P2 |
| `spinner` | `ui/app.js:183` | Checking (spinner + word) | icon only | Existing CSS ring spinner (.spinner). Keep it, do not redraw; listed so every 'Checking/Installing/Downloading' state uses it with a screen-reader word. | Checking | 11, 14 | P1 |
| `not-forever` | `ui/app.js:273` | not for Forever (flag) | icon + short word | The forever loop with a diagonal slash through it. *Note: Visible 'Not Forever' in --warn. Keep a word: new users can't guess the loop symbol.* | Not for Forever: no 16001 interface or _Forever toc found | 12, 14 | P2 |
| `pinned` | `ui/app.js:274` | pinned (flag) | icon only | Pushpin seen at 45 degrees, needle down-left. | Pinned: updates held back | 12, 14, 16 | P1 |
| `ignored` | `ui/app.js:275` | ignored (flag) | icon only | Eye outline with a diagonal slash. | Ignored | 12, 14, 16 | P2 |
| `beta` | `ui/app.js:300` | beta (next to Update available) | icon only | Small conical lab flask with a liquid line. Pre-release build. | Pre-release (beta) | 12, 14 | P3 |
| `update` | `ui/app.js:302` | Update (row button) | icon only | Ember arrow: a solid upward arrow sitting on a short horizontal bar (the anvil face). The app's signature action icon, drawn in accent brass. *Note: Primary brass button, icon only, ~28px square.* | Update <addon name> | 12, 14, 16 | P1 |
| `retry` | `ui/app.js:285` | Retry (row button after a failed update) | icon only | Counter-clockwise circular arrow with the head at 10 o'clock. | Retry updating <addon name> | 14, 16 | P1 |
| `more` | `ui/app.js:303` | ··· (row options) | icon only | Three dots in a row (horizontal ellipsis), dots 2px at 16px. *Note: Already has this aria-label; swap the text dots for the glyph.* | Options for <addon name> | 16 | P1 |
| `update` | `ui/app.js:304` | Update (options menu) | icon + word (word stays) | Ember arrow: a solid upward arrow sitting on a short horizontal bar (the anvil face). The app's signature action icon, drawn in accent brass. *Note: Menu items keep words; icon goes in front.* | Update | 12, 14, 16 | P2 |
| `reinstall` | `ui/app.js:304` | Reinstall (options menu) | icon + word (word stays) | Down arrow into a tray, with a circular arrow curling round the tray's left side. | Reinstall | 14, 16 | P2 |
| `install` | `ui/app.js:304` | Install (options menu) | icon + word (word stays) | Down arrow dropping into an open tray (a U-shaped bracket). | Install | 14, 16 | P2 |
| `pinned` | `ui/app.js:305` | Pin version (options menu) | icon + word (word stays) | Pushpin seen at 45 degrees, needle down-left. | Pin version | 12, 14, 16 | P2 |
| `unpin` | `ui/app.js:305` | Allow updates (options menu) | icon + word (word stays) | Pushpin with a diagonal slash. | Allow updates | 14, 16 | P2 |
| `ignored` | `ui/app.js:306` | Ignore / Unignore (options menu) | icon + word (word stays) | Eye outline with a diagonal slash. | Ignore / Unignore | 12, 14, 16 | P2 |
| `remove` | `ui/app.js:307` | Remove (options menu) | icon + word (word stays) | Bin with lid and two vertical lines. Destructive: only ever drawn in --bad red next to the word. *Note: Destructive: word stays.* | Remove | 14, 16 | P2 |
| `needs` | `ui/app.js:291` | Needs: X | icon + word (word stays) | Puzzle piece. A missing required addon (dependency). *Note: Icon replaces the word 'Needs:'; addon names stay.* | Needs another addon: | 12, 14 | P2 |
| `install` | `ui/app.js:292` | install (mini button beside a missing dependency) | icon only | Down arrow dropping into an open tray (a U-shaped bracket). | Install <dependency name> | 14, 16 | P2 |
| `folder` | `ui/app.js:296` | 2 folders (sub-line when no category/author) | icon + number | Plain folder with a tab, closed. | 2 folders | 14, 16 | P3 |

## Find addons

| ID | Where | Current text | Proposed | Icon description | Accessible label | Sizes (px) | Priority |
|---|---|---|---|---|---|---|---|
| `filter` | `ui/index.html:72` | Type (label) | icon only | Funnel. *Note: The select already has aria-label 'Addon type'; the option texts stay words.* | Addon type | 14 | P3 |
| `sort` | `ui/index.html:74` | Sort (label) | icon only | Three horizontal lines of decreasing length. *Note: Select already labelled; options stay words.* | Sort catalogue | 14 | P3 |
| `catalogue` | `ui/app.js:770` | 120 in the catalogue | icon + number | Open ledger book, two pages, a ribbon bookmark hanging from the spine. *Note: Also app.js:1007.* | 120 addons in the catalogue | 14, 16 | P2 |
| `update-elsewhere` | `ui/app.js:770` | · 4,500 more on CurseForge | icon + number | Upward arrow leaving the top-right corner of a square (external update). Generic, never the CurseForge logo: 'an update exists but you fetch it on its site'. *Note: Reuses the external-source arrow: these results come from CurseForge's search.* | 4,500 more on CurseForge | 12, 14, 16 | P2 |
| `refresh` | `ui/index.html:89` | Refresh catalogue | icon only | Single clockwise circular arrow, head at 2 o'clock. Generic reload, used only for the catalogue. | Refresh catalogue | 16 | P2 |
| `install` | `ui/index.html:93` | Install (GitHub repo offer) | icon + word (word stays) | Down arrow dropping into an open tray (a U-shaped bracket). *Note: The offer sentence stays words.* | Install <owner/repo> from GitHub | 14, 16 | P3 |
| `downloads` | `ui/index.html:98` | Downloads (column heading) | icon only | Down arrow over three short horizontal tally bars. A download COUNT, kept visibly different from the 'install' tray arrow. *Note: Other headings stay words.* | Downloads. Sort highest to lowest. | 12, 14 | P3 |
| `forever` | `ui/app.js:731` | Forever (badge) | icon only | Infinity loop drawn as one continuous stroke, slightly flattened. Marks a WoW: Forever build. Generic symbol, not a Blizzard mark. | Has a WoW: Forever build | 12, 14 | P1 |
| `not-forever` | `ui/app.js:731` | No Forever build (badge) | icon + short word | The forever loop with a diagonal slash through it. *Note: Visible 'No Forever'.* | No WoW: Forever build | 12, 14 | P1 |
| `check` | `ui/app.js:738` | installed (badge) | icon only | Single bold check mark, no circle. Replaces the CSS text glyph and the ' ✓' text in chips. *Note: Also curse rows app.js:931.* | Installed | 12, 14, 16 | P1 |
| `downloads` | `ui/app.js:740` | 2.3M (download count) | icon + number | Down arrow over three short horizontal tally bars. A download COUNT, kept visibly different from the 'install' tray arrow. *Note: Keep the existing title text as the tooltip. TEST-COUPLED: '2,000,000 downloads, all time, counted on GitHub'.* | 2,300,000 downloads, all time, counted on GitHub | 12, 14 | P1 |
| `clock` | `ui/app.js:740` | updated 3 days ago | icon + number | Circle with hands at 10 and 12. Times and ages. *Note: Visible: clock + '3d' / '2w' / '5mo' / '1y'.* | Updated 3 days ago | 12, 14 | P2 |
| `install` | `ui/app.js:743` | Install (row button) | icon + word (word stays) | Down arrow dropping into an open tray (a U-shaped bracket). *Note: First-time users need the word; icon in front.* | Install <addon name> | 14, 16 | P1 |
| `reinstall` | `ui/app.js:743` | Reinstall (row button) | icon only | Down arrow into a tray, with a circular arrow curling round the tray's left side. | Reinstall <addon name> | 14, 16 | P2 |
| `link-only` | `ui/app.js:743` | link only (badge) | icon + short word | Single chain link with a small arrow out to the upper right. 'You can only open its page; AddonForge cannot download it'. *Note: Also app.js:933. Visible 'Link'.* | Link only: get it from its page | 12, 14, 16 | P2 |
| `spinner` | `ui/app.js:1167` | Installing (spinner + word) | icon only | Existing CSS ring spinner (.spinner). Keep it, do not redraw; listed so every 'Checking/Installing/Downloading' state uses it with a screen-reader word. *Note: Also app.js:1033, 1175.* | Installing | 11, 14 | P2 |
| `chevron-down` | `ui/index.html:106` | Show 50 more | icon + number | Down-pointing chevron for open disclosure and 'show more'. *Note: Visible: chevron + '50'.* | Show 50 more from CurseForge | 12, 14 | P3 |
| `update-elsewhere` | `ui/app.js:958` | 300 of 4,500 from CurseForge | icon + number | Upward arrow leaving the top-right corner of a square (external update). Generic, never the CurseForge logo: 'an update exists but you fetch it on its site'. *Note: Visible '300 / 4,500'.* | 300 of 4,500 from CurseForge | 12, 14, 16 | P3 |

## Starter packs

| ID | Where | Current text | Proposed | Icon description | Accessible label | Sizes (px) | Priority |
|---|---|---|---|---|---|---|---|
| `chevron-right` | `ui/style.css:114` | ▸ / ▾ before 'New to addons? Start here' | icon only | Right-pointing chevron for collapsed disclosure. *Note: Text glyphs at style.css:114-115 become chevron-right / chevron-down.* | (decorative; summary text is the label) | 12 | P3 |
| `install` | `ui/app.js:1086` | Install all (4) | icon + number | Down arrow dropping into an open tray (a U-shaped bracket). *Note: Visible: install icon + 'All' + count.* | Install all 4 addons in this pack | 14, 16 | P2 |
| `check` | `ui/app.js:1086` | Installed (pack button, disabled) | icon only | Single bold check mark, no circle. Replaces the CSS text glyph and the ' ✓' text in chips. *Note: 'Nothing to install' stays words.* | Every installable addon in this pack is installed | 12, 14, 16 | P2 |
| `spinner` | `ui/app.js:1112` | 2 / 5: AddonName (pack install progress) | icon + number | Existing CSS ring spinner (.spinner). Keep it, do not redraw; listed so every 'Checking/Installing/Downloading' state uses it with a screen-reader word. *Note: Visible: spinner + '2/5'; the name moves to aria-label.* | Installing 2 of 5: AddonName | 11, 14 | P2 |
| `check` | `ui/app.js:1083` | ' ✓' text after an installed chip | icon only | Single bold check mark, no circle. Replaces the CSS text glyph and the ' ✓' text in chips. *Note: Chip title already says 'Installed'.* | Installed | 12, 14, 16 | P2 |
| `key` | `ui/app.js:1081` | (dashed chip, title 'Needs a Wago key') | icon only | Old-fashioned bit key, bow ring at the left. 'Needs a Wago key'. *Note: Adds a small key in front of the chip name; colour alone isn't enough.* | Needs a Wago key (Settings) | 12, 14 | P3 |
| `link-only` | `ui/app.js:1081` | (dashed chip, title 'Link only') | icon only | Single chain link with a small arrow out to the upper right. 'You can only open its page; AddonForge cannot download it'. | Link only, not installable from here | 12, 14, 16 | P3 |

## Details window

| ID | Where | Current text | Proposed | Icon description | Accessible label | Sizes (px) | Priority |
|---|---|---|---|---|---|---|---|
| `close` | `ui/index.html:225` | × (close) | icon only | X made of two 45-degree strokes, 10px span at 16px. *Note: Already has aria-label 'Close'.* | Close | 16, 20 | P1 |
| `check` | `ui/app.js:831` | Installed 2.1 | icon + number | Single bold check mark, no circle. Replaces the CSS text glyph and the ' ✓' text in chips. *Note: TEST-COUPLED: /Installed 2.*Available 3 \(beta\)/ in detail-meta; keep the words in sr-only spans.* | Installed version 2.1 | 12, 14, 16 | P1 |
| `update` | `ui/app.js:832` | Available 2.3 (beta) | icon + number | Ember arrow: a solid upward arrow sitting on a short horizontal bar (the anvil face). The app's signature action icon, drawn in accent brass. *Note: Beta shown with the beta icon.* | Available version 2.3 (beta) | 12, 14, 16 | P1 |
| `downloads` | `ui/app.js:833` | 2.3M downloads | icon + number | Down arrow over three short horizontal tally bars. A download COUNT, kept visibly different from the 'install' tray arrow. | 2.3 million downloads | 12, 14 | P1 |
| `clock` | `ui/app.js:834` | updated 3 days ago | icon + number | Circle with hands at 10 and 12. Times and ages. | Updated 3 days ago | 12, 14 | P2 |
| `forever` | `ui/app.js:836` | Forever / No Forever build / installed badges | icon only | Infinity loop drawn as one continuous stroke, slightly flattened. Marks a WoW: Forever build. Generic symbol, not a Blizzard mark. *Note: Same rule as the list rows.* | Has a WoW: Forever build / No WoW: Forever build / Installed | 12, 14 | P2 |
| `folder` | `ui/app.js:839` | Folders: A, B | icon + word (word stays) | Plain folder with a tab, closed. | Folders: | 14, 16 | P3 |
| `external` | `ui/index.html:237` | Open its page | icon + short word | Square with an arrow leaving through the top-right corner, square open at that corner. *Note: Visible word 'Page'.* | Open its page in your browser | 12, 14, 16 | P2 |
| `install` | `ui/index.html:238` | Install / Reinstall | icon + word (word stays) | Down arrow dropping into an open tray (a U-shaped bracket). | Install / Reinstall | 14, 16 | P2 |

## Settings

| ID | Where | Current text | Proposed | Icon description | Accessible label | Sizes (px) | Priority |
|---|---|---|---|---|---|---|---|
| `folder-open` | `ui/index.html:134` | Browse… | icon + short word | Open folder, front flap angled down, with three small dots inside ('choose'). *Note: Keep 'Browse'.* | Choose the WoW folder | 16 | P2 |
| `detect` | `ui/index.html:135` | Detect | icon + word (word stays) | Hard-drive box (rounded rectangle with a status dot) with a small magnifier overlapping its corner. | Detect WoW installations | 16 | P3 |
| `spinner` | `ui/app.js:1225` | Scanning drives… | icon + word (word stays) | Existing CSS ring spinner (.spinner). Keep it, do not redraw; listed so every 'Checking/Installing/Downloading' state uses it with a screen-reader word. | Scanning drives | 11, 14 | P3 |
| `folder` | `ui/index.html:139` | Open the AddOns folder (link) | icon + word (word stays) | Plain folder with a tab, closed. | Open the AddOns folder | 14, 16 | P3 |
| `app-update` | `ui/index.html:150` | Check for an AddonForge update now | icon + word (word stays) | The AddonForge anvil silhouette with a short ember arrow rising from its face. Means 'AddonForge itself has a new version', never used for addon updates. | Check for an AddonForge update now | 16, 20 | P3 |
| `export` | `ui/index.html:158` | Export… | icon + word (word stays) | Tray with an arrow rising out of it. | Export addon list | 16 | P2 |
| `import` | `ui/index.html:159` | Import… | icon + word (word stays) | Tray with an arrow descending into it from the side (curved in), to stay distinct from 'install'. | Import addon list | 16 | P2 |
| `share` | `ui/index.html:160` | Copy share link | icon + short word | Chain link with a small plus/spark: 'a link that carries your list'. *Note: Visible 'Share link'.* | Copy share link | 16 | P2 |
| `preview` | `ui/index.html:164` | Show what's in it | icon + short word | Open eye outline with a pupil. *Note: Visible 'Preview'. Nothing installs on this button, which the hint already says.* | Show what's in this share link | 16 | P2 |
| `catalogue` | `ui/app.js:1372` | 5 in the list | icon + number | Open ledger book, two pages, a ribbon bookmark hanging from the spine. *Note: Import-plan summary line.* | 5 addons in the list | 14, 16 | P2 |
| `check` | `ui/app.js:1372` | 2 already installed | icon + number | Single bold check mark, no circle. Replaces the CSS text glyph and the ' ✓' text in chips. | 2 already installed | 12, 14, 16 | P2 |
| `install` | `ui/app.js:1372` | 2 to install | icon + number | Down arrow dropping into an open tray (a U-shaped bracket). | 2 to install | 14, 16 | P2 |
| `blocked` | `ui/app.js:1372` | 1 can't be installed automatically | icon + number | Circle with a diagonal bar. 'Can't be installed automatically'. *Note: Per-row reason (r.why) stays words.* | 1 can't be installed automatically | 12, 14 | P2 |
| `check` | `ui/app.js:1375` | installed (import plan row) | icon only | Single bold check mark, no circle. Replaces the CSS text glyph and the ' ✓' text in chips. | Already installed | 12, 14, 16 | P3 |
| `install` | `ui/app.js:1378` | Install 2 missing | icon + word (word stays) | Down arrow dropping into an open tray (a U-shaped bracket). *Note: Bulk install confirmation: the word stays.* | Install 2 missing addons | 14, 16 | P2 |
| `spinner` | `ui/app.js:1386` | 1 / 2: AddonName (import progress) | icon + number | Existing CSS ring spinner (.spinner). Keep it, do not redraw; listed so every 'Checking/Installing/Downloading' state uses it with a screen-reader word. | Installing 1 of 2: AddonName | 11, 14 | P3 |
| `backup` | `ui/index.html:175` | Back up the WTF folder | icon + short word | Archive box with a small shield on its front. *Note: Visible 'Back up WTF'.* | Back up the WTF folder | 16 | P2 |
| `spinner` | `ui/app.js:1304` | Backing up… | icon + word (word stays) | Existing CSS ring spinner (.spinner). Keep it, do not redraw; listed so every 'Checking/Installing/Downloading' state uses it with a screen-reader word. | Backing up | 11, 14 | P3 |
| `folder` | `ui/index.html:176` | Open the backups folder (link) | icon + word (word stays) | Plain folder with a tab, closed. | Open the backups folder | 14, 16 | P3 |
| `mail` | `ui/index.html:189` | Email | icon + word (word stays) | Envelope with V flap. *Note: Sends a report off the PC: word stays.* | Email a problem report | 16 | P3 |
| `copy` | `ui/index.html:190` | Copy diagnostics | icon + short word | Two overlapping sheets, back one offset up-left. *Note: Visible 'Diagnostics'.* | Copy diagnostics | 16 | P3 |
| `log-file` | `ui/index.html:191` | Open the log file (link) | icon + word (word stays) | Sheet with folded corner and three text lines. | Open the log file | 14, 16 | P3 |
| `chat` | `ui/index.html:202` | Join the Pocket Forge Discord | icon + word (word stays) | Speech bubble with a tail bottom-left. Generic community chat, not the Discord logo. *Note: Generic chat bubble, never the Discord logo.* | Join the Pocket Forge Discord | 16 | P3 |
| `heart` | `ui/index.html:214` | Support the dev (About link) | icon + word (word stays) | Simple heart outline. *Note: Money link: word stays.* | Support the dev on Ko-fi | 12, 14 | P3 |
| `catalogue` | `ui/app.js:1213` | Catalogue: 120 addons · latest from GitHub | icon + number | Open ledger book, two pages, a ribbon bookmark hanging from the spine. *Note: Only the count; the source/signature explanation stays words.* | Catalogue: 120 addons | 14, 16 | P3 |
| `settings-cog` | `ui/index.html:130` | Section labels: WoW install, Updates, Addon list, Backups, Report a problem, Discord, About | icon + word (word stays) | Six-tooth gear with chamfered (45-degree cut) teeth and a hollow hub. Forge-workshop gear, not a rounded phone cog. *Note: Optional: folder, update, addon-stack, backup, attention, chat, info in front of each label.* | (decorative) | 16, 20 | P3 |

## Toasts

| ID | Where | Current text | Proposed | Icon description | Accessible label | Sizes (px) | Priority |
|---|---|---|---|---|---|---|---|
| `check` | `ui/app.js:89` | Every success toast (Installed X, Removed X, Diagnostics copied…) | icon + word (word stays) | Single bold check mark, no circle. Replaces the CSS text glyph and the ' ✓' text in chips. *Note: Add the icon with a CSS ::before on .toast (mask-image url to the sprite), not in textContent. TEST-COUPLED: tests read the toast text.* | (decorative; toast text is read by role=status) | 12, 14, 16 | P2 |
| `error` | `ui/app.js:89` | Every error toast (.toast.bad) | icon + word (word stays) | Octagon with an X inside (a stop-plate). Used for failed checks and failed updates. *Note: Error text must stay words.* | (decorative) | 12, 14, 16 | P2 |
| `update` | `ui/app.js:582` | 5 updated, 1 failed (Zulu), 1 skipped | icon + number | Ember arrow: a solid upward arrow sitting on a short horizontal bar (the anvil face). The app's signature action icon, drawn in accent brass. *Note: Visible: ember 5 · error 1 (Zulu) · skip 1. RISKY: tests expect /^5 updated/ and /1 updated, 1 failed \(Zulu\)/ on the toast text; only do it if the text stays in an sr-only span and tests are updated to read it. Otherwise leave as text.* | 5 updated, 1 failed (Zulu), 1 skipped | 12, 14, 16 | P3 |
| `skip` | `ui/app.js:588` | N skipped (Update all summary) | icon + number | Two right chevrons and a bar (skip forward). *Note: Part of the row above.* | N skipped | 12, 14 | P3 |

## Icon list (deduplicated)

61 icons: **18 P1**, **27 P2**, **16 P3** (an icon's priority is its highest-priority use). `spinner` is the existing CSS ring and is not redrawn.

| Icon | Priority | Sizes (px) | Used in |
|---|---|---|---|
| `addon-stack` | P1 | 14, 16 | 2 uses: ui/index.html:19, ui/index.html:50 |
| `attention` | P1 | 12, 14, 16 | 1 use: ui/index.html:51 |
| `check` | P1 | 12, 14, 16 | 8 uses: ui/app.js:175, ui/app.js:738, ui/app.js:1086, ui/app.js:1083, ui/app.js:831, ui/app.js:1372, ui/app.js:1375, ui/app.js:89 |
| `check-updates` | P1 | 16 | 1 use: ui/index.html:46 |
| `close` | P1 | 16, 20 | 1 use: ui/index.html:225 |
| `downloads` | P1 | 12, 14 | 3 uses: ui/index.html:98, ui/app.js:740, ui/app.js:833 |
| `error` | P1 | 12, 14, 16 | 2 uses: ui/app.js:178, ui/app.js:89 |
| `forever` | P1 | 12, 14 | 2 uses: ui/app.js:731, ui/app.js:836 |
| `install` | P1 | 14, 16 | 8 uses: ui/app.js:304, ui/app.js:292, ui/index.html:93, ui/app.js:743, ui/app.js:1086, ui/index.html:238, ui/app.js:1372, ui/app.js:1378 |
| `more` | P1 | 16 | 1 use: ui/app.js:303 |
| `not-forever` | P1 | 12, 14 | 2 uses: ui/app.js:273, ui/app.js:731 |
| `pinned` | P1 | 12, 14, 16 | 2 uses: ui/app.js:274, ui/app.js:305 |
| `rescan` | P1 | 16 | 1 use: ui/index.html:45 |
| `retry` | P1 | 14, 16 | 1 use: ui/app.js:285 |
| `spinner` | P1 | 11, 14 | 8 uses: ui/app.js:1467, ui/app.js:530, ui/app.js:183, ui/app.js:1167, ui/app.js:1112, ui/app.js:1225, ui/app.js:1386, ui/app.js:1304 |
| `update` | P1 | 12, 14, 16 | 7 uses: ui/app.js:262, ui/index.html:50, ui/app.js:176, ui/app.js:302, ui/app.js:304, ui/app.js:832, ui/app.js:582 |
| `update-elsewhere` | P1 | 12, 14, 16 | 4 uses: ui/index.html:50, ui/app.js:177, ui/app.js:770, ui/app.js:958 |
| `zip-install` | P1 | 16 | 1 use: ui/index.html:44 |
| `app-update` | P2 | 16, 20 | 2 uses: ui/app.js:1453, ui/index.html:150 |
| `backup` | P2 | 16 | 1 use: ui/index.html:175 |
| `blocked` | P2 | 12, 14 | 1 use: ui/app.js:1372 |
| `catalogue` | P2 | 14, 16 | 3 uses: ui/app.js:770, ui/app.js:1372, ui/app.js:1213 |
| `clock` | P2 | 12, 14 | 3 uses: ui/app.js:537, ui/app.js:740, ui/app.js:834 |
| `export` | P2 | 16 | 1 use: ui/index.html:158 |
| `external` | P2 | 12, 14, 16 | 1 use: ui/index.html:237 |
| `find` | P2 | 16 | 1 use: ui/index.html:20 |
| `folder` | P2 | 14, 16 | 5 uses: ui/index.html:221, ui/app.js:296, ui/app.js:839, ui/index.html:139, ui/index.html:176 |
| `folder-open` | P2 | 16 | 1 use: ui/index.html:134 |
| `ignored` | P2 | 12, 14, 16 | 3 uses: ui/index.html:53, ui/app.js:275, ui/app.js:306 |
| `import` | P2 | 16 | 1 use: ui/index.html:159 |
| `key` | P2 | 12, 14 | 2 uses: ui/app.js:181, ui/app.js:1081 |
| `link-broken` | P2 | 12, 14 | 1 use: ui/app.js:180 |
| `link-only` | P2 | 12, 14, 16 | 3 uses: ui/app.js:179, ui/app.js:743, ui/app.js:1081 |
| `needs` | P2 | 12, 14 | 1 use: ui/app.js:291 |
| `not-checked` | P2 | 12, 14 | 1 use: ui/app.js:182 |
| `pack` | P2 | 16 | 1 use: ui/index.html:21 |
| `patch` | P2 | 14, 16 | 1 use: ui/app.js:346 |
| `plug` | P2 | 12, 14 | 1 use: ui/app.js:1216 |
| `preview` | P2 | 16 | 1 use: ui/index.html:164 |
| `refresh` | P2 | 16 | 1 use: ui/index.html:89 |
| `reinstall` | P2 | 14, 16 | 2 uses: ui/app.js:304, ui/app.js:743 |
| `remove` | P2 | 14, 16 | 1 use: ui/app.js:307 |
| `settings-cog` | P2 | 16, 20 | 3 uses: ui/index.html:16, ui/index.html:22, ui/index.html:130 |
| `share` | P2 | 16 | 1 use: ui/index.html:160 |
| `unpin` | P2 | 14, 16 | 1 use: ui/app.js:305 |
| `beta` | P3 | 12, 14 | 1 use: ui/app.js:300 |
| `chat` | P3 | 16 | 1 use: ui/index.html:202 |
| `chevron-down` | P3 | 12, 14 | 1 use: ui/index.html:106 |
| `chevron-right` | P3 | 12 | 1 use: ui/style.css:114 |
| `copy` | P3 | 16 | 1 use: ui/index.html:190 |
| `detect` | P3 | 16 | 1 use: ui/index.html:135 |
| `filter` | P3 | 14 | 1 use: ui/index.html:72 |
| `heart` | P3 | 12, 14 | 1 use: ui/index.html:214 |
| `info` | P3 | 14, 16 | 1 use: ui/index.html:57 |
| `log-file` | P3 | 14, 16 | 1 use: ui/index.html:191 |
| `mail` | P3 | 16 | 1 use: ui/index.html:189 |
| `search` | P3 | 16 | 1 use: ui/style.css:253 |
| `skip` | P3 | 12, 14 | 1 use: ui/app.js:588 |
| `sort` | P3 | 14 | 1 use: ui/index.html:74 |
| `sort-asc` | P3 | 10, 12 | 1 use: ui/style.css:311 |
| `sort-desc` | P3 | 10, 12 | 1 use: ui/style.css:312 |

## Art brief: the AddonForge icon set

- **Identity.** The forge: brass on charcoal, a quiet ledger of addons. Icons are small, precise tools on a workbench, not stickers. App-specific metaphors borrow from the forge (ingots for addons, the anvil face under the update arrow, a stop-plate for errors); everything else stays plainly conventional so nobody has to learn it.
- **Grid.** 16 x 16 master on a 1px pixel grid, 1px padding (14px live area). Export the same symbols at 10-20px; keep strokes on whole or half pixels so 12px and 14px stay sharp on 100% and 150% Windows scaling.
- **Stroke and shape.** 1.5px outline at 16px, square caps, mitred joins, 45-degree chamfered corners in place of round ones (the forged-metal cut). Fills only for tiny solids (dots, the update arrow head). No gradients, glows or drop shadows; the app's big icon keeps the gradients.
- **Colour.** Every symbol uses `currentColor` so it inherits the existing tokens: text `--text #eeeae2`, quiet `--muted #b1b0a9`, brass accent `--accent #d5ae61` / `--accent-2 #e8c987` (update, primary actions), `--ok #91bf82` (check), `--warn` (attention, not-forever, pinned, update-elsewhere), `--bad` (error, remove), `--info` (spinner, forever, beta). On the brass primary button the icon takes `--accent-ink #211a0e`.
- **Finish.** Flat, matte, single colour. Optical weight matched to 12px Segoe UI text at 13px body size so an icon + number reads as one unit; leave 4px between icon and number.
- **How it differs from other Pocket Forge apps.** The studio's games use glossy, candy, gradient icons. AddonForge's set is the opposite: monochrome line icons tinted by status, built for a dense desktop table and the same calm tone as its serif small-caps wordmark. No emoji anywhere.
- **Must not.** No third-party logos (GitHub, CurseForge, Wago, WoWInterface, TukUI, Discord, Blizzard/WoW marks). The Forever mark is a generic infinity loop.
- **Delivery.** One SVG sprite in `ui/icons/`, plain SVG with no scripts or external references (the security check and CSP apply), plus a contact sheet PNG at 12/14/16/20px on the real background for Chris and Pocket QA to review.

## Words that must stay words

| What | Why |
|---|---|
| Every confirm dialog: Remove, Move to Recycle Bin, Install anyway, Continue, Cancel, OK (app.js:94-119, 429-430, 472, 578, 1044, 1155, 1186, 1508, 1593) | Destructive or consent decisions. The button must say exactly what happens. |
| The ZIP preview list and wrong-game warning (app.js:1498-1529) | Safety confirmation before files are written; 'replace installed folder' vs 'install new folder' must be read, not decoded. |
| Report on GitHub and Email (index.html:188-189) and the report hint text | They send a report off the PC. Consent text, so words (an icon may sit in front). |
| Support the dev (index.html:214) | A money link. Words stay; the heart is optional decoration. |
| Source names: GitHub, CurseForge, WoWInterface, TukUI, Wago (source column, src picker, detail meta, hints) | They are other companies' trademarks. Drawing their logos needs permission and their brand rules; words are also clearer than five lookalike marks. |
| Error notes and explainError text, the wrong-edition note, patch 'Load out of date AddOns' sentence, ForeverSVFix note, live-folder banner | They explain what went wrong and what to do. An icon can lead, the sentence stays. |
| Self-update banner buttons 'Update now' and 'Skip this one' (index.html:28-29) | Update now restarts the app and Skip is a lasting choice for that version; both need plain words. |
| Filter and sort dropdown options (index.html:42, 73, 75-86) | Native <select> options can't show SVG, and 'Needs attention' / 'Not updated for this patch' aren't guessable as icons. |
| Column headings Addon, Source, Status, Category | Headings are labels for screen readers and sorting; only 'Downloads' becomes an icon. |
| Tab names, the 'New to addons? Start here' guide, settings hints, About/privacy paragraphs, empty-state messages | First-run explanations and privacy promises. Tabs get icon + word, never icon only. |
| 'Save' on the install path and 'Install' on catalogue rows | Commit actions a new user must recognise on first sight. Icons sit in front, words stay. |
| Addon names, version strings, folder names, the app version line | Data, not labels. |
| The 'Not for Forever' / 'No Forever' word next to its icon | The infinity loop isn't self-explanatory to a newcomer, and the warning matters (addons may error). |

## Open questions for Chris

- **Tabs:** this plan keeps words on the four tabs (icon + word). Icon-only tabs would save space but hurt first-run clarity.
- **Update all:** proposed as ember arrow + "All" + count. If Chris prefers the full "Update all" wording, it becomes icon + word.
