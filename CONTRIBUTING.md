# Contributing

## Adding an addon to the catalogue

The catalogue is [`catalog/forever.json`](catalog/forever.json). It is a pointer list, not a host: each entry says where the author publishes releases, and AddonForge downloads straight from there. We never copy zips anywhere.

**WoW addons only.** The catalogue lists in-game addons: Lua, XML and textures that go in the `AddOns` folder. It does not list desktop programs, installers or companion apps, or addons that are front ends for one, even if the addon zip on its own is clean.

1. Fork the repo and add one object to the `addons` array.
2. Run `node scripts/validate-catalog.js` (it also runs on your pull request).
3. Open the pull request. Say in a sentence where you checked that the Forever build exists.

What happens next: the maintainer reviews it and merges it. The app only trusts a catalogue on GitHub that carries the project's signature (`catalog/forever.json.sig`), so after merging the maintainer re-signs the file. Until then, and in any build made before your entry, people see the catalogue built into their copy of the app. You don't need to do anything about signing, and a pull request should never touch the `.sig` file.

Don't want to fork? Open an **Add an addon** issue with the addon's name and where the author publishes it, and it will be added for you.

An entry looks like this:

```json
{
  "id": "bigwigs",
  "name": "BigWigs",
  "desc": "Boss encounter alerts and timers.",
  "category": "Bosses",
  "github": "BigWigsMods/BigWigs",
  "wago": "5NRegwG3",
  "wowi": 5086,
  "curse": 2382,
  "folders": ["BigWigs", "BigWigs_Core", "BigWigs_Options", "BigWigs_Plugins"],
  "url": "https://github.com/BigWigsMods/BigWigs",
  "forever": true
}
```

| Field | Required | Meaning |
|---|---|---|
| `id` | yes | kebab-case, unique |
| `name` | yes | display name |
| `folders` | yes | top-level folders the zip installs into `Interface\AddOns`. Used to recognise what's already on disk. |
| `group_required_dependencies` | no | group the first folder's direct required dependencies into this addon; defaults to `false`. See below. |
| `github` | one source | `owner/repo` that publishes GitHub Releases. Preferred: no key, no rate limit when the release has a `release.json` (the BigWigs packager makes one). |
| `wago` | one source | Wago Addons project id. AddonForge no longer downloads from Wago (its updater keys are Patreon-only), so a Wago id only gives a link and helps recognise installed folders. Use a GitHub, WoWInterface or TukUI source where one exists. |
| `wowi` | one source | WoWInterface file id. |
| `tukui` | one source | TukUI slug (`elvui`, `tukui`). |
| `curse` | no | CurseForge project id. Release builds can install from it unless `curse_locked` says the author opted out; other builds treat it as a link. |
| `curse_locked` | no | `true` when the author has switched off third-party downloads on CurseForge. The `curse` id then only gives a link. Needs a `curse` id. |
| `asset_hint` | no | substring that picks the right zip when a release has several and no `release.json`, e.g. `"-forever"`. |
| `forever` | no | `true` if the author ships a Forever build (interface 16001), `false` if not yet, leave out if unsure. Be honest: `true` suppresses the "not for Forever" warning. |
| `desc`, `category`, `url` | no | shown in Browse |
| `notice` | no | one short line (160 chars) shown in amber on the installed row. For "remove this once X is fixed" situations. |
| `added` | no | `YYYY-MM-DD` the entry was added. Kept for the record and for sorting later. |
| `icon` | no | https image for Browse, on GitHub, `media.forgecdn.net`, Wago or WoWInterface. Other hosts are refused. Leave it out to use the GitHub avatar. |
| `github_moved_from` | no | earlier `owner/repo` names when the author renamed or moved the repo. Installs from an old name follow `github`, so whoever registers the old name later can't ship updates to them. |
| `github_gone` | no | `owner/repo` names the author deleted. Installs from them fall back to the entry's other sources. |

Set `group_required_dependencies: true` only when the download bundles the
first folder's required dependencies, as Questie does with QuestieDB. Keep those
dependencies out of `folders` so they do not identify the addon on their own.
When the first folder is present, its direct `Dependencies` / `RequiredDeps`
join the package unless another managed or identified package owns them.
This opt-in skips optional dependencies, does not follow dependency chains, and
leaves dependencies claimed by multiple opted-in packages unassigned. Existing
module grouping still applies.
This controls grouping only; update checks still use the source's package version.

Rules:

- Only the author's own publishing location. Unofficial mirrors (for example `curseforge-mirror/*` or `hippuli/*`) are refused; several authors have DMCA'd them.
- No zips, no binaries, no scripts in this repo. The catalogue is JSON only.
- If an author asks for their addon to be removed, it goes.

## Code changes

Rust core in `src-tauri/`, plain HTML/JS in `ui/`. Before opening a pull request, run:

```
node scripts/security-check.mjs
cd src-tauri && cargo test
node scripts/test-ui.js
node scripts/test-share.js
```

All four must pass; GitHub runs them on your pull request too. Security protections (the content security policy, TLS checks, the zip safety rules, signature checks) are never switched off or loosened, even to make something work; `security-check.mjs` fails the build if one is. Keep the promises in the README: no accounts, no ads, no analytics, no server of ours in the loop, and the CurseForge API key stays out of the repo and goes only to api.curseforge.com.

Headless mode is the quickest way to test without the window:

```
addonforge.exe --cli scan
addonforge.exe --cli check
addonforge.exe --cli resolve all
```
