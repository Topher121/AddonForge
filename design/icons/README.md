# Icons over words · 16 December 2026

Use icons wherever meaning survives, and pair counts with icons. Each icon has an accessible name through its control or nearby text. Keep words for install and reinstall, bulk actions, menu choices, version comparisons, compatibility warnings, provider restrictions, errors, confirmations and recovery. The four navigation tabs stay named. A tooltip alone would make these decisions too easy to misread.

The audit is a proposal. The implemented set uses the inline SVG paths in `ui/app.js` and inherits the charcoal ledger's brass and status colours through `ui/style.css`. Use a 24-unit grid, two-unit strokes and bevelled joins. No external sprite request or raster export is needed. Edit the paths directly. The existing spinner remains in use.

With Playwright on NODE_PATH and Edge installed, run from the repository root.

```sh
node design/icons/verify.cjs b248681
node design/icons/verify.cjs
```

The first command captures the original interface from the base commit. The second checks the changed controls at 980 and 760 pixels wide and rebuilds the 16, 20 and 24 pixel contact sheet. Both use synthetic rows and a stubbed desktop bridge. The 980 × 660 captures for My addons, Find addons, Settings and details stay in the local `proof/` directory. They cover layout, not native installation or network activity.
