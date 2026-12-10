# AddonForge FAQ

Short, honest answers to the questions people actually ask. If yours isn't here, ask in the [Discord](https://discord.gg/2qyV5kxT9h) (#addonforge) or email PocketForgeStudios@proton.me.

## Is it safe?

As safe as we know how to make it, and you can check the reasoning yourself because the code is all open.

- The Windows files are code-signed by **Pocket Forge Studios Ltd**. Right-click the file → Properties → Digital Signatures to see it. If the signature is missing or names someone else, don't run it.
- AddonForge never runs anything from an addon. Addons are Lua, XML and pictures. Any zip containing a program (an `.exe`, `.dll` or anything that starts like one, whatever it's called) is refused outright. Stray scripts and shortcuts are left out of the install and named in a message.
- It only writes inside your game's `AddOns` folder, plus its own settings and backups.
- Its own updates are checked against a signature and a checksum before they're used.

Windows may still show a blue "Windows protected your PC" box for a new release. That's SmartScreen being cautious about a new file, not a virus warning. If **Windows Defender** says it found a threat, that's different: don't turn Defender off or add an exclusion. Tell us the build number and the exact detection name instead.

## Does it collect anything about me?

No. No account, no ads, no analytics, no tracking, and no server of ours in the middle. It talks directly to the sites addons are published on (GitHub, CurseForge, WoWInterface, TukUI) and to this project's GitHub page for the addon list and its own updates. Like any web request, those sites can see your IP address and which addons are being checked. The full list of sites is in the [README](../README.md#code-signing-policy).

GitHub counts how many times release files are downloaded, so we get a rough, anonymous count of how often AddonForge starts. That's all.

## What does it download, and from where?

Addons come straight from where their author publishes them: GitHub releases, CurseForge (only when the author allows other apps to download), WoWInterface or TukUI. We never host or copy addon files.

When it starts, AddonForge also reads three small files from this project on GitHub: the addon list (the catalogue), download totals for sorting, and a note saying whether a newer AddonForge exists. Clicking an addon fetches its description, a preview picture and the latest changelog.

## Where are my files?

On Windows:

| What | Where |
|---|---|
| Your addons | your game's `Interface\AddOns` folder, as always |
| Addon settings | your game's `WTF` folder (AddonForge only ever reads it) |
| Backups of `WTF` | `Documents\AddonForge backups` |
| AddonForge's settings and log | `%APPDATA%\AddonForge` |
| The installed app | `%LOCALAPPDATA%\AddonForge` (the portable exe is wherever you put it) |

Settings → About shows the exact settings file, and Settings → Report a problem has a button to open the log.

## An update broke an addon. How do I undo it?

AddonForge doesn't keep old versions of addons, so there's no single "undo" button. What you can do:

1. **Pin it** (the ··· menu on its row → Pin version) so it stops updating while the author fixes it.
2. **Get the older version** from the author's page (click the addon, then **Open its page**), download the zip of the release you want, then use **Install downloaded ZIP** in AddonForge (or drop the zip on its window).
3. **If your settings for it got mixed up**, close WoW and unzip one of the backups in `Documents\AddonForge backups` over your `WTF` folder. AddonForge backs `WTF` up before each round of updates and keeps the newest five automatic backups.

If AddonForge **itself** misbehaves after updating, the previous version is kept for one more launch (`addonforge.exe.old` in `%LOCALAPPDATA%\AddonForge` for the installed copy, or next to the portable exe), and you can always reinstall from the [releases page](https://github.com/Topher121/AddonForge/releases/latest). Your addons and settings aren't affected.

## Why is an addon I want missing from Find addons?

A few possible reasons:

- **It isn't in the catalogue yet.** Try the CurseForge search, or paste its GitHub link. You can also ask for it to be added (see below).
- **There's no Forever build.** The list is for WoW: Forever only. If the author hasn't made a Forever version, it may be listed with a warning, or not at all.
- **The author only allows downloads through CurseForge's own app.** AddonForge shows the addon with a link to its page instead of a download button. We respect that choice.
- **It only lives on Wago.** Wago's downloads for addon managers need a paid supporter key, so AddonForge links to the Wago page instead.

To request one: open an [Add an addon issue](https://github.com/Topher121/AddonForge/issues/new/choose), or see [CONTRIBUTING.md](../CONTRIBUTING.md) to add it yourself.

## Why does an installed addon say "No update source found"?

Its files don't say where it came from, it isn't in the catalogue, and CurseForge didn't recognise it either. It still works in game; AddonForge just can't update it. Reinstalling it through AddonForge (catalogue, CurseForge search or GitHub link) fixes that.

## Does it work with Classic or Retail?

No, AddonForge is for **WoW: Forever** only. The addon list, starter packs and CurseForge search are all Forever versions. It can tell when an addon in your Forever folder is really a Retail or Classic build and warns you, because the game won't load it. Support for other versions isn't planned right now.

## Do I need to close WoW?

Yes, close it before installing or updating. Windows won't let AddonForge swap a folder the game has open, and addons only reload when the game starts anyway. Backups are safest with WoW closed too.

## It can't find my WoW folder.

Go to Settings and use **Browse…** to pick the Forever folder yourself. It's usually `World of Warcraft\_forever_` inside wherever Battle.net installed the game.

## Can I share my addon list with friends?

Yes. Settings → **Copy share link** gives you one line to paste into Discord. It opens a page listing the addons, even for people without AddonForge, and pasting it into AddonForge offers to install what's missing. The list lives inside the link itself, so no server stores it. It holds addon names and sources only, no settings or personal details.

## How do I report a bug?

Settings → **Report a problem**. It builds a report with your AddonForge version, install folder, addon list and the last few log lines, with your Windows username replaced by a placeholder. Then either:

- **Report on GitHub** opens an issue form with the report filled in. You can read it and change it before you submit.
- **Email** opens your mail app with the report, addressed to PocketForgeStudios@proton.me.
- **Copy diagnostics** just shows you the report, to paste wherever you like.

Nothing is sent until you press submit or send.

## Is it free?

Yes, and open source under the MIT licence. There's a Ko-fi link if you'd like to tip; it unlocks nothing.

AddonForge is an independent project, not affiliated with Blizzard Entertainment, CurseForge, Overwolf, Wago, WoWInterface or TukUI.
