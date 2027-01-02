//! AddonForge core: Tauri commands the UI calls over IPC.

mod backup;
mod catalog;
mod fingerprint;
#[cfg(test)]
mod curse_files_tests;
#[cfg(test)]
mod curse_files_unit_tests;
mod icons;
mod install;
pub mod log;
mod recycle;
mod selfupdate;
mod signing;
mod sources;
mod state;
mod wow;

use catalog::{Catalog, CatalogEntry, Stats};
use serde::{Deserialize, Serialize};
use sources::{normalize_version, Remote, ResolveOpts, Source};
use state::{AppState, Installed};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::State;
use tokio::sync::{Mutex, Semaphore};
use wow::{AddonFolder, WowInstall};

pub const USER_AGENT: &str = concat!(
    "AddonForge/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/Topher121/AddonForge)"
);
pub const REPO_URL: &str = "https://github.com/Topher121/AddonForge";
pub const SUPPORT_EMAIL: &str = "PocketForgeStudios@proton.me";

struct App {
    client: reqwest::Client,
    state: Mutex<AppState>,
    catalog: Mutex<Option<(Catalog, &'static str)>>,
    stats: Mutex<Option<Stats>>,
    /// icon key -> data URL, for this run (disk cache underneath).
    icon_cache: Mutex<HashMap<String, Option<String>>>,
}

type Shared = Arc<App>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

// ---------------------------------------------------------------- packages

#[derive(Serialize, Clone, Debug)]
pub struct MissingDep {
    pub folder: String,
    pub catalog_id: Option<String>,
    pub name: Option<String>,
}

#[derive(Serialize, Clone, Debug)]
pub struct Package {
    pub key: String,
    pub name: String,
    pub folders: Vec<String>,
    pub installed_version: Option<String>,
    /// A manually installed Questie and QuestieDB pair in GitHub bundle format.
    #[serde(skip)]
    installed_bundle_version: Option<String>,
    /// The folder this row was named and versioned from.
    #[serde(skip)]
    primary_folder: String,
    /// The CurseForge file or files the folders' fingerprints say are installed.
    /// More than one when their contents are identical.
    #[serde(skip)]
    installed_curse: Vec<sources::curseforge::InstalledFile>,
    pub author: Option<String>,
    pub notes: Option<String>,
    pub source: Option<Source>,
    pub source_label: String,
    pub source_url: Option<String>,
    pub curse_id: Option<u64>,
    pub catalog_id: Option<String>,
    /// Catalogue `notice` for this addon, shown on its row.
    pub notice: Option<String>,
    pub supports_forever: bool,
    /// Highest Forever-range `## Interface:` number in any of its folders (the
    /// patch-day check compares it with the client's own number).
    pub forever_interface: Option<u32>,
    /// True when AddonForge installed this itself (exact version known).
    pub managed: bool,
    /// True when an older build recorded this addon but its files can't be shown
    /// to be the ones that build installed.
    pub recorded: bool,
    pub pinned: bool,
    pub ignored: bool,
    pub missing_deps: Vec<MissingDep>,
    /// `## IconTexture` of the first folder that has one (resolved lazily by `package_icons`).
    pub icon_texture: Option<String>,
    pub remote_version: Option<String>,
    pub remote_forever: Option<bool>,
    pub remote_prerelease: bool,
    pub update_available: bool,
    /// ok | update | curse-update | unknown | curse-only | link-only | no-source | no-key | error | checking
    pub status: String,
    pub note: String,
    /// Helper scripts the last install left out (only set on install results).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<String>,
    /// Set when the addon's files are plainly for another edition of the game
    /// ("Retail 12.0.7"), e.g. a Retail Leatrix in a Forever folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wrong_edition: Option<String>,
}

/// Flag installed addons whose TOCs only name another edition of the game. On
/// Forever, Classic Era numbers are NOT flagged: the game offers to load those as
/// out of date, and many still work. Only Retail and the other Classic editions
/// (a different game entirely) are, because they install fine and then fail.
fn mark_wrong_edition(pkgs: &mut [Package], folders: &[AddonFolder], flavor: &str, client: Option<u32>) {
    let by_name: HashMap<String, &AddonFolder> = folders.iter().map(|f| (f.folder.to_ascii_lowercase(), f)).collect();
    for p in pkgs.iter_mut() {
        let fs: Vec<&AddonFolder> = p.folders.iter().filter_map(|n| by_name.get(&n.to_ascii_lowercase()).copied()).collect();
        let verdicts: Vec<Option<bool>> = fs.iter().map(|f| wow::fits_game(f, flavor, client)).collect();
        if verdicts.contains(&Some(true)) || !verdicts.contains(&Some(false)) {
            continue;
        }
        let nums: Vec<u32> = fs.iter().flat_map(|f| f.interfaces.iter().copied()).collect();
        if flavor == "forever" && nums.iter().any(|n| (10000..20000).contains(n)) {
            continue;
        }
        let mut labels: Vec<String> = Vec::new();
        for n in nums {
            let label = format!("{} {}", wow::edition_name(n), wow::interface_version(n));
            if !labels.contains(&label) {
                labels.push(label);
            }
        }
        labels.truncate(3);
        if !labels.is_empty() {
            p.wrong_edition = Some(labels.join(", "));
        }
    }
}

fn addons_dir(install: &str) -> PathBuf {
    Path::new(install).join("Interface").join("AddOns")
}

// A GitHub URL without a listed source is for the user to open. Twitch Emotes,
// for example, unpacks beyond the archive safety limit.
fn github_link_only(e: &CatalogEntry) -> bool {
    e.github.is_none() && e.curse.is_none() && e.wowi.is_none() && e.tukui.is_none()
        && e.wago.is_none() && e.url.as_deref().is_some_and(|url| url.starts_with("https://github.com/"))
}

// Pasted repositories and older shared lists can still name a withdrawn source.
fn check_catalog_download(cat: &Catalog, src: &Source) -> Result<(), String> {
    let Source::Github(repo) = src else { return Ok(()) };
    if let Some(entry) = cat.addons.iter().find(|e| {
        github_link_only(e) && e.url.as_deref().and_then(sources::parse_github_repo)
            .is_some_and(|r| r.eq_ignore_ascii_case(repo))
    }) {
        return Err(entry.notice.clone().unwrap_or_else(|| format!("Get {} from its GitHub page", entry.name)));
    }
    Ok(())
}

fn pick_source(
    entry: Option<&CatalogEntry>,
    f: &AddonFolder,
    managed: Option<&Installed>,
) -> Option<Source> {
    if entry.is_some_and(github_link_only) {
        return None;
    }
    // What we installed it from wins: it's what the user chose. Wago is the
    // exception since build 25: its updater keys went Patreon-only, so a
    // package once installed from Wago falls through to any other source.
    if let Some(m) = managed {
        if let Some(s) = Source::from_parts(&m.source, &m.source_id) {
            // The author moved the repo: follow the catalogue's current name, so
            // whoever registers the old name cannot ship updates to this install.
            let mut retired = false;
            if let (Source::Github(saved), Some(e)) = (&s, entry) {
                if let Some(current) = &e.github {
                    if e.github_moved_from.iter().any(|old| old.eq_ignore_ascii_case(saved)) {
                        return Some(Source::Github(current.clone()));
                    }
                }
                // The repo was deleted: use whatever else the entry offers.
                retired = e.github_gone.iter().any(|gone| gone.eq_ignore_ascii_case(saved));
            }
            if !retired && !matches!(s, Source::Wago(_)) {
                return Some(s);
            }
        }
    }
    if let Some(e) = entry {
        if let Some(r) = &e.github {
            return Some(Source::Github(r.clone()));
        }
        if sources::curseforge::available() && !e.curse_locked {
            if let Some(c) = e.curse {
                return Some(Source::Curse(c));
            }
        }
        if let Some(i) = e.wowi {
            return Some(Source::Wowi(i));
        }
        if let Some(t) = &e.tukui {
            return Some(Source::Tukui(t.clone()));
        }
    }
    if sources::curseforge::available() {
        if let Some(c) = f.curse {
            return Some(Source::Curse(c));
        }
    }
    if let Some(i) = f.wowi {
        return Some(Source::Wowi(i));
    }
    if let Some(site) = &f.website {
        if let Some(repo) = sources::parse_github_repo(site) {
            return Some(Source::Github(repo));
        }
    }
    None
}

/// Group scanned folders into packages and attach sources.
fn build_packages(st: &AppState, cat: &Catalog, folders: &[AddonFolder]) -> Vec<Package> {
    let mut by_folder: HashMap<String, &CatalogEntry> = HashMap::new();
    let mut by_wago: HashMap<&str, &CatalogEntry> = HashMap::new();
    let mut by_curse: HashMap<u64, &CatalogEntry> = HashMap::new();
    let mut by_wowi: HashMap<u64, &CatalogEntry> = HashMap::new();
    for e in &cat.addons {
        for f in &e.folders {
            by_folder.insert(f.to_ascii_lowercase(), e);
        }
        if let Some(w) = &e.wago {
            by_wago.insert(w.as_str(), e);
        }
        if let Some(c) = e.curse {
            by_curse.insert(c, e);
        }
        if let Some(i) = e.wowi {
            by_wowi.insert(i, e);
        }
    }

    // Nothing on disk says a held CurseForge project is this QuestieDB, but it
    // could be, so keep the database separate rather than risk the hold.
    let held_db: Vec<AddonFolder>;
    let folders = match unplaced_db_hold(st, cat, folders) {
        Some(id) => {
            held_db = folders.iter().cloned().map(|mut f| {
                if f.folder.eq_ignore_ascii_case("QuestieDB") {
                    f.curse = Some(id);
                }
                f
            }).collect();
            &held_db[..]
        }
        None => folders,
    };

    // Folders we installed ourselves are authoritative: they stay with their package.
    let mut managed_folder: HashMap<String, &str> = HashMap::new();
    for (key, rec) in &st.installed {
        for f in &rec.folders {
            managed_folder.insert(f.to_ascii_lowercase(), key.as_str());
        }
    }
    for (key, rec) in &st.unverified {
        for f in rec.folders.iter().filter(|f| unverified_claim(st, cat, key, rec, f)) {
            managed_folder.entry(f.to_ascii_lowercase()).or_insert(key.as_str());
        }
    }
    let on_disk: HashMap<String, &AddonFolder> =
        folders.iter().map(|f| (f.folder.to_ascii_lowercase(), f)).collect();
    let questie = cat.addons.iter().find(|e| e.id == "questie");
    // Issue #8: CurseForge publishes QuestieDB as its own project, ahead of the
    // GitHub bundle. A QuestieDB that came from CurseForge (and that we did not
    // install) is checked as itself, and Questie then updates from CurseForge
    // too, because the GitHub bundle would overwrite the separate QuestieDB.
    let questie_db_split = !managed_folder.contains_key("questiedb")
        && on_disk.get("questiedb").and_then(|f| f.curse).is_some_and(|id| {
            Some(id) != questie.and_then(|e| e.curse)
        });
    // An independent Trace can reuse a recorded path, with or without source IDs.
    let recorded_questie = managed_folder.get("questie").copied();
    let bundled_trace = on_disk.contains_key("questie")
        && managed_folder.get("questietrace").is_none_or(|owner| Some(*owner) == recorded_questie)
        && on_disk.get("questietrace").is_some_and(|f| original_trace(st, &f.folder));
    // A hold on a component's own row outlives whatever gave that row its key,
    // including the catalogue entry QuestieTrace had before Questie shipped it.
    let held_component = |f: &AddonFolder| -> Option<String> {
        if !questie_component(&f.folder) || managed_folder.contains_key(&f.folder.to_ascii_lowercase()) {
            return None;
        }
        let retired = f.folder.eq_ignore_ascii_case("QuestieTrace").then(|| RETIRED_TRACE.to_string());
        retired.into_iter().chain([format!("folder:{}", f.folder)]).find(|key| st.held(key))
    };
    let separate_component = |f: &AddonFolder| {
        (!bundled_trace && f.folder.eq_ignore_ascii_case("QuestieTrace"))
            || (f.folder.eq_ignore_ascii_case("QuestieDB")
                && (!on_disk.contains_key("questie") || held_component(f).is_some()))
    };
    // A component can fingerprint as the whole bundle even after Questie is gone.
    let folder_curse = |f: &AddonFolder| f.curse.filter(|&id| {
        !separate_component(f) || Some(id) != questie.and_then(|e| e.curse)
    });

    // First pass: direct keys (managed / catalogue / ids / standalone).
    let direct_key = |f: &AddonFolder| -> (String, Option<&CatalogEntry>) {
        let folder_name = f.folder.to_ascii_lowercase();
        // A leftover component must not resurrect a missing Questie.
        let managed_owner = managed_folder.get(&folder_name).copied().filter(|&key| {
            !separate_component(f) || (key != "cat:questie" && Some(key) != recorded_questie)
        });
        let questie_db = f.folder.eq_ignore_ascii_case("QuestieDB");
        let questie_owner = recorded_questie.unwrap_or("cat:questie");
        let cat_entry = by_folder
            .get(&folder_name)
            .copied()
            // QuestieDB can be installed separately. Group only when Questie is present
            // and no other package owns the database folder.
            .filter(|e| e.id != "questie" || !questie_db || (
                !questie_db_split
                    && on_disk.contains_key("questie")
                    && managed_owner.unwrap_or(questie_owner) == questie_owner
            ))
            .or_else(|| f.wago.as_deref().and_then(|w| by_wago.get(w).copied()))
            .or_else(|| folder_curse(f).and_then(|c| by_curse.get(&c).copied()))
            .or_else(|| f.wowi.and_then(|i| by_wowi.get(&i).copied()))
            .filter(|e| e.id != "questie" || !separate_component(f));
        if let Some(k) = managed_owner {
            let entry = k
                .strip_prefix("cat:")
                .and_then(|id| cat.addons.iter().find(|e| e.id == id))
                .or(cat_entry);
            return (k.to_string(), entry);
        }
        if separate_component(f) && !folder_curse(f).is_some_and(|id| st.held(&format!("curse:{id}"))) {
            if let Some(key) = held_component(f) {
                return (key, None);
            }
        }
        let key = if questie_component(&f.folder) && cat_entry.is_some_and(|e| e.id == "questie") {
            questie_owner.to_string()
        } else if let Some(e) = cat_entry {
            format!("cat:{}", e.id)
        } else if let Some(w) = f.wago.as_ref().filter(|w| {
            !separate_component(f) || Some(*w) != questie.and_then(|e| e.wago.as_ref())
        }) {
            format!("wago:{w}")
        } else if let Some(i) = f.wowi.filter(|&id| {
            !separate_component(f) || Some(id) != questie.and_then(|e| e.wowi)
        }) {
            format!("wowi:{i}")
        } else if let Some(c) = folder_curse(f) {
            format!("curse:{c}")
        } else {
            format!("folder:{}", f.folder)
        };
        (key, cat_entry)
    };

    // Prefer an explicit parent, then a required dependency backed by Group
    // or a shared name stem (e.g. DBM-GUI -> DBM-Core).
    fn module_of<'a>(f: &AddonFolder, on_disk: &HashMap<String, &'a AddonFolder>) -> Option<&'a AddonFolder> {
        if let Some(p) = &f.part_of {
            if let Some(parent) = on_disk.get(&p.to_ascii_lowercase()) {
                return Some(parent);
            }
        }
        if let Some(group) = &f.group {
            if f.dependencies.iter().any(|d| d.eq_ignore_ascii_case(group)) {
                if let Some(parent) = on_disk.get(&group.to_ascii_lowercase()) {
                    if !parent.folder.eq_ignore_ascii_case(&f.folder) {
                        return Some(parent);
                    }
                }
            }
        }
        stem_parent(f, on_disk)
    }
    // A required dependency whose name stem matches (Details_Streamer -> Details).
    fn stem_parent<'a>(f: &AddonFolder, on_disk: &HashMap<String, &'a AddonFolder>) -> Option<&'a AddonFolder> {
        let stem = |s: &str| s.split(['_', '-']).next().unwrap_or(s).to_ascii_lowercase();
        let my_stem = stem(&f.folder);
        f.dependencies.iter().filter_map(|d| on_disk.get(&d.to_ascii_lowercase()).copied())
            .find(|parent| parent.folder != f.folder && stem(&parent.folder) == my_stem)
    }

    let mut keyed: Vec<(String, Option<&CatalogEntry>, &AddonFolder)> = Vec::with_capacity(folders.len());
    for f in folders {
        let (k, e) = direct_key(f);
        keyed.push((k, e, f));
    }
    let has_package_owner = |key: &str, folder: &AddonFolder| {
        !key.starts_with("folder:")
            || separate_component(folder)
            || managed_folder.contains_key(&folder.folder.to_ascii_lowercase())
    };
    // Resolve existing module ownership before adopting required dependencies.
    let key_of: HashMap<String, (String, Option<&CatalogEntry>)> = keyed
        .iter()
        .map(|(k, e, f)| (f.folder.to_ascii_lowercase(), (k.clone(), *e)))
        .collect();
    // A Wago id alone no longer owns a folder named after its parent: Wago is
    // not a source, and authors tag plugins that ship inside the main zip
    // (Details_Streamer) with their own Wago ids. Such a folder joins Details.
    let wago_plugin = |key: &str, folder: &AddonFolder| {
        key.starts_with("wago:")
            && !managed_folder.contains_key(&folder.folder.to_ascii_lowercase())
            && stem_parent(folder, &on_disk).is_some()
    };
    for item in keyed.iter_mut() {
        if has_package_owner(&item.0, item.2) && !wago_plugin(&item.0, item.2) {
            continue;
        }
        let mut cur = item.2;
        for _ in 0..4 {
            let Some(parent) = module_of(cur, &on_disk) else { break };
            let Some((k, e)) = key_of.get(&parent.folder.to_ascii_lowercase()) else { break };
            item.0 = k.clone();
            item.1 = *e;
            // An identified package owns this module even if it
            // depends on another package in the same group.
            if has_package_owner(k, parent) {
                break;
            }
            cur = parent;
        }
    }

    // Adopt unowned dependency groups only after their module membership is known.
    let required_roots: Vec<_> = keyed.iter().filter_map(|(key, entry, f)| {
        let e = entry.filter(|e| e.group_required_dependencies)?;
        let primary = e.folders.first()?;
        primary.eq_ignore_ascii_case(&f.folder).then(|| (key.clone(), e, *f))
    }).collect();
    let mut adopted = HashMap::new();
    for (key, _, f) in &keyed {
        if has_package_owner(key, f) || key != &format!("folder:{}", f.folder)
            || f.folder.to_ascii_lowercase().starts_with("blizzard_")
        {
            continue;
        }
        let mut roots = required_roots.iter().filter(|(_, _, root)| {
            root.dependencies.iter().any(|name| name.eq_ignore_ascii_case(&f.folder))
        });
        let Some((owner, entry, _)) = roots.next() else { continue };
        if roots.next().is_none() {
            adopted.insert(key.clone(), (owner.clone(), *entry));
        }
    }
    for item in &mut keyed {
        if let Some((key, entry)) = adopted.get(&item.0) {
            item.0 = key.clone();
            item.1 = Some(*entry);
        }
    }

    // key -> (entry, folders)
    let mut groups: Vec<(String, Option<&CatalogEntry>, Vec<&AddonFolder>)> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for (key, entry, f) in keyed {
        match index.get(&key) {
            Some(&i) => {
                groups[i].2.push(f);
                if groups[i].1.is_none() {
                    groups[i].1 = entry;
                }
            }
            None => {
                index.insert(key.clone(), groups.len());
                groups.push((key, entry, vec![f]));
            }
        }
    }

    let mut out = Vec::new();
    for (key, entry, fs) in groups {
        let in_group: Vec<String> = fs.iter().map(|f| f.folder.to_ascii_lowercase()).collect();
        let is_root = |f: &AddonFolder| {
            !f.dependencies.iter().any(|d| in_group.contains(&d.to_ascii_lowercase()))
                && f.part_of.as_ref().map(|p| !in_group.contains(&p.to_ascii_lowercase())).unwrap_or(true)
        };
        let primary = entry
            .filter(|e| e.group_required_dependencies)
            .and_then(|e| e.folders.first())
            .and_then(|name| fs.iter().copied().find(|f| f.folder.eq_ignore_ascii_case(name)))
            .or_else(|| fs.iter()
                .min_by_key(|f| (!is_root(f), f.folder.len(), f.folder.clone()))
                .copied())
            .unwrap();
        let managed = st.installed.get(&key);
        // An unverified record still knows which source the user chose.
        let recorded = managed.or_else(|| st.unverified.get(&key).filter(|rec| fs.iter().any(|f| rec.claims(&f.folder))));
        let name = match entry {
            Some(e) => e.name.clone(),
            None if separate_component(primary) && primary.title.eq_ignore_ascii_case("Questie") =>
                primary.folder.clone(),
            None => primary.title.clone(),
        };
        // Its version may be another game's, so the addon's own number outranks it.
        let outdated = |recorded: &str| managed.is_none() && primary.version.as_deref().map(normalize_version)
            .is_some_and(|v| v.starts_with(|c: char| c.is_ascii_digit()) && !recorded.to_ascii_lowercase().contains(&v));
        let installed_version = recorded.map(|m| m.version.clone()).filter(|v| !v.is_empty() && !outdated(v))
            .or_else(|| entry.filter(|e| e.group_required_dependencies).and_then(|_| primary.version.clone()))
            .or_else(|| fs.iter().find_map(|f| f.version.clone()))
            .filter(|v| !v.is_empty() && !v.starts_with('@'));
        // The catalogue's link-only rule applies to every folder's TOC.
        let source = pick_source(entry, primary, recorded)
            .or_else(|| fs.iter().find_map(|f| pick_source(entry, f, None)))
            // A TOC link or fingerprint for the bundle isn't a component updater.
            .filter(|s| !separate_component(primary) || !questie.is_some_and(|e| entry_offers(e, s)));
        let source = match entry {
            Some(e) if questie_db_split && e.id == "questie" && recorded.is_none()
                && !e.curse_locked && sources::curseforge::available() =>
                e.curse.map(Source::Curse).or(source),
            _ => source,
        };
        let installed_bundle_version = if managed.is_none()
            && primary.folder.eq_ignore_ascii_case("Questie")
            && matches!(&source, Some(Source::Github(repo)) if repo.eq_ignore_ascii_case("Questie/Questie"))
        {
            let database_version = fs.iter().find(|f| f.folder.eq_ignore_ascii_case("QuestieDB"))
                .and_then(|f| f.version.as_deref());
            primary.version.as_deref().zip(database_version).map(|(questie, database)| {
                format!("Questie-v{}+v{}", normalize_version(questie), normalize_version(database))
            })
        } else {
            None
        };
        let link_only = entry.is_some_and(github_link_only);
        let curse_id = if link_only {
            None
        } else {
            entry.and_then(|e| e.curse).or_else(|| fs.iter().find_map(|f| folder_curse(f)))
        };
        let supports_forever = fs.iter().any(|f| f.supports_forever());
        let forever_interface = fs
            .iter()
            .flat_map(|f| f.interfaces.iter().copied())
            .filter(|n| wow::FOREVER_INTERFACE_RANGE.contains(n))
            .max();

        // Required dependencies that are not on disk at all.
        let mut missing: Vec<MissingDep> = Vec::new();
        for f in &fs {
            for d in &f.dependencies {
                let dl = d.to_ascii_lowercase();
                if dl.starts_with("blizzard_") || on_disk.contains_key(&dl) || in_group.contains(&dl) {
                    continue;
                }
                if missing.iter().any(|m| m.folder.eq_ignore_ascii_case(d)) {
                    continue;
                }
                let ce = by_folder.get(&dl).copied();
                missing.push(MissingDep {
                    folder: d.clone(),
                    catalog_id: ce.map(|e| e.id.clone()),
                    name: ce.map(|e| e.name.clone()),
                });
            }
        }

        let mut notice = entry.and_then(|e| e.notice.clone()).filter(|n| !n.trim().is_empty());
        let (status, mut note) = match &source {
            Some(Source::Wago(_)) => (
                "no-source".to_string(),
                "Wago isn't a source any more (its updater keys are Patreon-only): reinstall from GitHub or CurseForge".to_string(),
            ),
            Some(_) => ("unknown".to_string(), String::new()),
            None if link_only => ("link-only".to_string(), String::new()),
            None if curse_id.is_some() => (
                "curse-only".to_string(),
                "Only on CurseForge: AddonForge can't update it, but the link works".to_string(),
            ),
            None => ("no-source".to_string(), "No update source found in its files".to_string()),
        };
        // One line per CurseForge-only row: the catalogue's own wording replaces
        // the generic sentence rather than appearing underneath it.
        if status == "curse-only" {
            if let Some(n) = notice.take() {
                note = n;
            }
        }
        // Link-only rows must never send people to the project page's main
        // Download button, which serves the Retail build on multi-edition projects.
        let curse_link = (status == "curse-only")
            .then(|| curse_id.map(|c| sources::curseforge::link_for(c, entry.and_then(|e| e.url.as_deref()), st.allow_prerelease)))
            .flatten();
        if curse_link.as_ref().is_some_and(|l| !l.exact) {
            note = format!("{} {}", note.trim_end(), sources::curseforge::PICK_FOREVER);
        }
        let mut folder_names: Vec<String> = fs.iter().map(|f| f.folder.clone()).collect();
        folder_names.sort();
        out.push(Package {
            pinned: st.pinned.contains(&key),
            ignored: st.ignored.contains(&key),
            key,
            name,
            folders: folder_names,
            installed_version,
            installed_bundle_version,
            primary_folder: primary.folder.clone(),
            installed_curse: Vec::new(),
            author: primary.author.clone(),
            notes: entry.map(|e| e.desc.clone()).filter(|d| !d.is_empty()).or_else(|| primary.notes.clone()),
            source_label: if link_only { "GitHub".into() } else { source.as_ref().map(|s| s.label()).unwrap_or_default() },
            source_url: curse_link
                .map(|l| l.url)
                .or_else(|| source.as_ref().map(|s| s.url()))
                .or_else(|| curse_id.map(|c| format!("https://www.curseforge.com/projects/{c}")))
                .or_else(|| entry.and_then(|e| e.url.clone())),
            source,
            curse_id,
            catalog_id: entry.map(|e| e.id.clone()),
            notice,
            supports_forever,
            forever_interface,
            managed: managed.is_some(),
            recorded: managed.is_none() && recorded.is_some(),
            missing_deps: missing,
            icon_texture: std::iter::once(primary)
                .chain(fs.iter().copied())
                .find_map(|f| f.icon_texture.clone()),
            remote_version: None,
            remote_forever: None,
            remote_prerelease: false,
            update_available: false,
            status,
            note,
            skipped: Vec::new(),
            wrong_edition: None,
        });
    }
    out.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
    out
}

async fn catalog_cached(app: &App) -> Catalog {
    let mut guard = app.catalog.lock().await;
    if guard.is_none() {
        let loaded = catalog::load(&app.client).await;
        logi!("catalogue loaded: {} entries ({})", loaded.0.addons.len(), loaded.1);
        *guard = Some(loaded);
    }
    guard.as_ref().unwrap().0.clone()
}

async fn stats_cached(app: &App) -> Stats {
    let mut guard = app.stats.lock().await;
    if guard.is_none() {
        let s = catalog::load_stats(&app.client).await;
        logi!("stats loaded: {} entries ({})", s.entries.len(), if s.updated.is_empty() { "none" } else { s.updated.as_str() });
        *guard = Some(s);
    }
    guard.as_ref().unwrap().clone()
}

/// Icon for one thing, via the run cache: `local:<install>|<texture>` or `url:<https>`.
async fn icon_cached(app: &App, cache_key: String, produce: impl std::future::Future<Output = Option<String>>) -> Option<String> {
    if let Some(v) = app.icon_cache.lock().await.get(&cache_key) {
        return v.clone();
    }
    let v = produce.await;
    app.icon_cache.lock().await.insert(cache_key, v.clone());
    v
}

fn entry_hint(cat: &Catalog, pkg: &Package) -> (Option<String>, Option<bool>) {
    let entry = pkg
        .catalog_id
        .as_ref()
        .and_then(|id| cat.addons.iter().find(|e| &e.id == id));
    (entry.and_then(|e| e.asset_hint.clone()), entry.and_then(|e| e.forever))
}

fn entry_offers(e: &CatalogEntry, src: &Source) -> bool {
    match src {
        Source::Github(repo) => e.github.as_deref().map(|g| g.eq_ignore_ascii_case(repo)).unwrap_or(false),
        Source::Wago(id) => e.wago.as_ref() == Some(id),
        Source::Wowi(id) => e.wowi == Some(*id),
        Source::Tukui(id) => e.tukui.as_ref() == Some(id),
        Source::Curse(id) => e.curse == Some(*id),
    }
}

fn entry_for_source<'a>(cat: &'a Catalog, key: &str, src: &Source) -> Option<&'a CatalogEntry> {
    key.strip_prefix("cat:").and_then(|id| cat.addons.iter().find(|e| e.id == id))
        .or_else(|| cat.addons.iter().find(|e| entry_offers(e, src)))
}

fn key_for_source(cat: &Catalog, st: &AppState, src: &Source, requested: Option<&str>) -> String {
    let entry = entry_for_source(cat, "", src);
    if let Some(key) = requested {
        // An imported list can't take a catalogue addon's identity for a source
        // that entry doesn't list.
        let claims_other_entry = key
            .strip_prefix("cat:")
            .and_then(|id| cat.addons.iter().find(|e| e.id == id))
            .is_some_and(|e| !entry_offers(e, src));
        if !claims_other_entry && (st.record(key).is_some() || entry.is_none()) {
            return key.to_string();
        }
    }
    let canonical = entry.map(|e| format!("cat:{}", e.id))
        .unwrap_or_else(|| format!("{}:{}", src.kind(), src.id()));
    if st.record(&canonical).is_some() {
        return canonical;
    }
    // Reuse an existing installation of this source.
    st.records().filter(|(_, rec)| {
        match (Source::from_parts(&rec.source, &rec.source_id), src) {
            (Some(Source::Github(a)), Source::Github(b)) => a.eq_ignore_ascii_case(b),
            (Some(a), b) => &a == b,
            _ => false,
        }
    }).map(|(key, _)| key).min().cloned().unwrap_or(canonical)
}

fn apply_remote(pkg: &mut Package, mut remote: Remote, vouched: Option<bool>) {
    if remote.forever == Some(false) && vouched == Some(true) {
        remote.forever = None;
    }
    let local = [pkg.installed_version.as_deref(), pkg.installed_bundle_version.as_deref()];
    let same = same_release(pkg, local.into_iter().flatten(), &remote.version, remote.file_id);
    pkg.update_available = !same;
    pkg.status = if same { "ok".into() } else { "update".into() };
    pkg.note = match remote.forever {
        Some(false) => "Latest release does not list a Forever build".into(),
        _ => String::new(),
    };
    pkg.remote_forever = remote.forever;
    pkg.remote_prerelease = remote.prerelease;
    pkg.remote_version = Some(remote.version);
}

/// Is the offered release the installed one? File ids decide when both are
/// known (names repeat across releases); otherwise the version names do.
///
/// A fingerprint covers an addon's code only, so a release that changed nothing
/// else looks like the installed one. For our own installs the record says which
/// was placed: if it names one of the files on disk and not the offered one, the
/// offered one is still an update.
fn same_release<'a>(
    pkg: &'a Package,
    local: impl Iterator<Item = &'a str>,
    offered: &str,
    offered_file: Option<u64>,
) -> bool {
    let mut installed_ids = pkg.installed_curse.iter().map(|f| f.file_id).filter(|id| *id > 0).peekable();
    if let Some(id) = offered_file {
        if installed_ids.peek().is_some() {
            if !installed_ids.any(|installed| installed == id) {
                return false;
            }
            if !pkg.managed {
                return true;
            }
            let recorded: Vec<&str> = local.collect();
            return recorded.iter().any(|v| sources::same_version(v, offered))
                || !recorded.iter().any(|v| pkg.installed_curse.iter().any(|f| sources::same_version(v, &f.name)));
        }
    }
    // Our own installs are named by their record alone.
    local.chain(pkg.installed_curse.iter().filter(|_| !pkg.managed).map(|f| f.name.as_str()))
        .any(|v| sources::same_version(v, offered))
}

fn questie_component(folder: &str) -> bool {
    folder.eq_ignore_ascii_case("QuestieDB") || folder.eq_ignore_ascii_case("QuestieTrace")
}

/// QuestieTrace's own catalogue entry, until 2026-12-17.
const RETIRED_TRACE: &str = "cat:questie-trace";
const TRACE_CURSE_ID: u64 = 1_695_789;

// The folder can be deleted and recreated, or have another copy unpacked over it,
// between scans. Only the exact files a bundle placed count as that bundle's.
fn original_trace(st: &AppState, folder: &str) -> bool {
    let Some(game) = st.install_path.as_deref() else { return false };
    let addons = addons_dir(game);
    if let Some(mark) = st.questie_trace_markers.get(Path::new(game)) {
        return install::trace_unchanged(&addons.join(folder), mark);
    }
    // Bundles from before build 49 have no marker.
    st.records().any(|(_, rec)| rec.claims("Questie") && rec.claims(folder) && bundle_placed(&addons, rec, folder))
}

/// Whether the QuestieDB or QuestieTrace here is the one the recorded bundle
/// placed, for bundles from before placements were marked.
fn bundle_placed(addons: &Path, rec: &Installed, folder: &str) -> bool {
    // An install can't predate AddonForge: such a time came from a wrong clock.
    const FIRST_BUILD: u64 = 1_790_035_200; // 2026-09-22
    let toc = |name: &str| wow::read_addon_dir(&addons.join(name), name);
    let names_version = |v: &str| {
        let v = normalize_version(v);
        !v.is_empty() && rec.version.to_ascii_lowercase()
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '.')
            .any(|part| part.trim_start_matches('v') == v)
    };
    let Some(component) = toc(folder) else { return false };
    if component.curse == Some(TRACE_CURSE_ID)
        || toc("Questie").and_then(|q| q.version)
            .is_some_and(|v| !rec.version.is_empty() && !rec.version.to_ascii_lowercase().contains(&normalize_version(&v)))
    {
        return false;
    }
    install::unchanged_since(&addons.join(folder), rec.installed_at)
        || (rec.installed_at < FIRST_BUILD && component.version.is_some_and(|v| names_version(&v)))
}

/// May an unverified record speak for this folder? For most addons yes. Questie's
/// extra folders also exist as separate addons, so they need better evidence.
fn unverified_claim(st: &AppState, cat: &Catalog, key: &str, rec: &Installed, folder: &str) -> bool {
    if !questie_component(folder) {
        return true;
    }
    if rec.claims("Questie") {
        return st.install_path.as_deref().is_some_and(|game| bundle_placed(&addons_dir(game), rec, folder));
    }
    let retired = key.strip_prefix("cat:").is_some_and(|id| !cat.addons.iter().any(|e| e.id == id));
    !retired || st.held(key)
}

fn unplaced_db_hold(st: &AppState, cat: &Catalog, folders: &[AddonFolder]) -> Option<u64> {
    let db = folders.iter().find(|f| f.folder.eq_ignore_ascii_case("QuestieDB"))?;
    let claimed = st.installed.values().any(|rec| rec.claims("QuestieDB"))
        || st.unverified.iter().any(|(key, rec)| rec.claims("QuestieDB") && unverified_claim(st, cat, key, rec, "QuestieDB"));
    if db.curse.is_some() || claimed {
        return None;
    }
    st.unplaced_curse_holds().into_iter().find(|id| {
        *id != TRACE_CURSE_ID
            && !folders.iter().any(|f| f.curse == Some(*id))
            && !cat.addons.iter().any(|e| e.curse == Some(*id))
    })
}

// A remnant has its own row, but its original bundle can still be reinstalled.
fn recorded_questie_remnant(st: &AppState, packages: &[Package], owner: &str, folder: &str) -> bool {
    let recorded = |records: &HashMap<String, Installed>| {
        records.get(owner).is_some_and(|rec| rec.claims("Questie") && rec.claims(folder))
    };
    let placed = if folder.eq_ignore_ascii_case("QuestieTrace") {
        original_trace(st, folder) && (owner == "cat:questie" || st.record(owner).is_some_and(|rec| rec.claims("Questie")))
    } else {
        recorded(&st.installed) || (recorded(&st.unverified)
            && st.install_path.as_deref().is_some_and(|game| bundle_placed(&addons_dir(game), &st.unverified[owner], folder)))
    };
    questie_component(folder) && placed
        && !packages.iter().flat_map(|p| &p.folders).any(|f| f.eq_ignore_ascii_case("Questie"))
}

/// Is this source the component's own project, rather than some other addon
/// that happens to contain a folder of the same name?
fn component_source(src: &Source, folder: &str) -> bool {
    match src {
        Source::Github(repo) => repo.eq_ignore_ascii_case(&format!("Questie/{folder}")),
        Source::Curse(id) => *id == TRACE_CURSE_ID && folder.eq_ignore_ascii_case("QuestieTrace"),
        _ => false,
    }
}

/// Packages other than Questie have no business replacing its extra folders,
/// whether they came with it or were put there separately.
fn protect_questie_components(protected: &mut HashMap<String, String>, packages: &[Package], key: &str, src: &Source) {
    for p in packages.iter().filter(|p| p.key != key) {
        let bundled = p.folders.iter().any(|f| f.eq_ignore_ascii_case("Questie"));
        let held = p.pinned || p.ignored;
        for folder in p.folders.iter().filter(|f| questie_component(f)) {
            // A database beside a Questie nobody recorded is open to a separate
            // CurseForge install, like any other addon put there by hand.
            let open = if bundled {
                folder.eq_ignore_ascii_case("QuestieDB") && !p.recorded
            } else {
                component_source(src, folder)
            };
            if held || !open {
                protected.entry(folder.to_ascii_lowercase()).or_insert_with(|| p.key.clone());
            }
        }
    }
}

fn protected_package_folders(st: &AppState, packages: &[Package], key: &str) -> HashMap<String, String> {
    let mut protected = HashMap::new();
    // An unverified claim blocks other packages too. Questie's extra folders
    // are left to the rows, which know which copy is on disk.
    for (owner, rec) in st.unverified.iter().filter(|(owner, _)| *owner != key) {
        for folder in rec.folders.iter().filter(|f| !questie_component(f)) {
            protected.insert(folder.to_ascii_lowercase(), owner.clone());
        }
    }
    // Include recorded claims; the installer only enforces them for existing folders.
    for (owner, rec) in &st.installed {
        if owner != key {
            for folder in &rec.folders {
                protected.insert(folder.to_ascii_lowercase(), owner.clone());
            }
        }
    }
    for package in packages {
        if package.key != key {
            for folder in &package.folders {
                if recorded_questie_remnant(st, packages, key, folder)
                    && !package.managed && !package.pinned && !package.ignored
                    && !st.pinned.contains(key) && !st.ignored.contains(key)
                {
                    continue;
                }
                protected.insert(folder.to_ascii_lowercase(), package.key.clone());
            }
        }
    }
    protected
}

/// A catalogue entry can be folded into another one (questie-trace became part
/// of Questie on 2026-12-17, because Questie's bundle ships QuestieTrace).
/// Folders still recorded under the removed entry's `cat:` key would block the
/// new owner's install forever, so the entry that now lists the folder may take
/// it over. Only unheld, retired `cat:` keys give way. Keep held owners in
/// the collision check so an archive without that folder can still install.
fn release_retired_entry_folders(
    protected: &mut HashMap<String, String>,
    st: &AppState,
    cat: &Catalog,
    entry: Option<&CatalogEntry>,
) {
    let Some(entry) = entry else { return };
    for folder in &entry.folders {
        let lower = folder.to_ascii_lowercase();
        let Some(owner) = protected.get_mut(&lower) else { continue };
        let Some(id) = owner.strip_prefix("cat:") else { continue };
        if id == entry.id || cat.addons.iter().any(|e| e.id == id) {
            continue;
        }
        if st.pinned.contains(owner) {
            owner.push_str(" (pinned)");
        } else if st.ignored.contains(owner) {
            owner.push_str(" (ignored)");
        } else {
            logi!("{folder} moves from retired {owner} to cat:{}", entry.id);
            protected.remove(&lower);
        }
    }
}

/// The caller holds the addons lock from the ownership check through record_install.
fn place_package_locked(
    zip: &Path,
    install: &str,
    st: &AppState,
    cat: &Catalog,
    key: &str,
    src: &Source,
) -> anyhow::Result<install::Placed> {
    if st.install_path.as_deref() != Some(install) {
        let _ = std::fs::remove_file(zip);
        anyhow::bail!("The selected game changed. Rescan before installing.");
    }
    let entry = entry_for_source(cat, key, src);
    let addons = addons_dir(install);
    let scan = || build_packages(st, cat, &scan_with_matches(install, st.held_questie_db()));
    let mut protected = if entry.is_some_and(|e| e.group_required_dependencies) {
        protected_package_folders(st, &scan(), key)
    } else {
        let mut protected = protected_package_folders(st, &[], key);
        if ["QuestieDB", "QuestieTrace"].iter().any(|f| addons.join(f).is_dir()) {
            protect_questie_components(&mut protected, &scan(), key, src);
        }
        protected
    };
    release_retired_entry_folders(&mut protected, st, cat, entry);
    let placed = install::place_locked(zip, &addons, &protected, entry.is_some_and(|e| e.id == "questie"))?;
    // What was looked up in these folders is no longer what is in them.
    sources::curseforge::forget_files(install, &placed.folders);
    Ok(placed)
}

fn record_placement(st: &mut AppState, key: &str, rec: &Installed, trace_marker: Option<String>) {
    record_trace_marker(st, &rec.folders, trace_marker);
    record_install(st, key, rec);
}

fn record_trace_marker(st: &mut AppState, placed: &[String], marker: Option<String>) {
    let Some(game) = st.install_path.as_deref() else { return };
    if let Some(mark) = marker {
        st.questie_trace_markers.insert(game.into(), mark);
    } else if placed.iter().any(|f| f.eq_ignore_ascii_case("QuestieTrace")) {
        st.questie_trace_markers.remove(Path::new(game));
    }
}

fn record_install(st: &mut AppState, key: &str, rec: &Installed) {
    st.forget_record(key);
    // Successful placement transfers any stale claims to the new owner.
    state::release_folders(&mut st.installed, &rec.folders);
    state::release_folders(&mut st.unverified, &rec.folders);
    st.installed.insert(key.to_string(), rec.clone());
}

/// A local ZIP belongs to no source, so existing records keep theirs. Only the
/// claims on Questie's own folders follow what the ZIP put there, so that the
/// next update and an explicit removal agree on whose QuestieTrace it is.
fn record_local_zip(st: &mut AppState, placed: &install::Placed, folders: &[AddonFolder]) {
    let in_zip = |name: &str| placed.folders.iter().any(|f| f.eq_ignore_ascii_case(name));
    record_trace_marker(st, &placed.folders, placed.questie_trace_marker.clone());
    if in_zip("QuestieTrace") {
        let trace = ["QuestieTrace".to_string()];
        if in_zip("Questie") {
            // Part of the bundle now, whoever had it before.
            state::release_folders(&mut st.installed, &trace);
            state::release_folders(&mut st.unverified, &trace);
            if let Some(questie) = st.records_mut().find(|rec| rec.claims("Questie")) {
                questie.folders.extend(trace);
            }
        } else {
            for questie in st.records_mut().filter(|rec| rec.claims("Questie")) {
                questie.folders.retain(|f| !f.eq_ignore_ascii_case("QuestieTrace"));
            }
        }
    }
    // Forget stale release versions for replaced folders; TOCs supply the new
    // version while source/ownership records continue to support future updates.
    for rec in st.records_mut().filter(|rec| placed.folders.iter().any(|f| rec.claims(f))) {
        // QuestieDB has a version of its own, which is not Questie's.
        let bundle = rec.claims("Questie");
        rec.version = folders.iter()
            .find(|f| rec.claims(&f.folder) && in_zip(&f.folder) && !(bundle && questie_component(&f.folder)))
            .and_then(|f| f.version.clone()).unwrap_or_default();
    }
}

async fn resolve_into(app: &App, pkg: &mut Package, cat: &Catalog) {
    let Some(src) = pkg.source.clone() else { return };
    let st = app.state.lock().await.clone();
    if matches!(src, Source::Wago(_)) {
        return;
    }
    let (hint, vouched) = entry_hint(cat, pkg);
    let opts = ResolveOpts {
        asset_hint: hint.as_deref(),
        wago_key: None,
        prerelease: st.allow_prerelease,
    };
    match sources::resolve(&app.client, &src, opts).await {
        Ok(r) => apply_remote(pkg, r, vouched),
        Err(e) => {
            let msg = e.to_string();
            if let Some(rest) = msg.strip_prefix(sources::curseforge::OPT_OUT) {
                // Not an error: the author only publishes through CurseForge's own app.
                pkg.status = "curse-only".into();
                // One line only: the catalogue's wording wins when it has one.
                pkg.note = pkg
                    .notice
                    .take()
                    .unwrap_or_else(|| format!("CurseForge{rest}; the link still works"));
                return;
            }
            loge!("check {}: {e}", pkg.key);
            pkg.status = "error".into();
            pkg.note = msg;
        }
    }
}

/// The version numbers inside a release name: "Bartender4-4.16.0" -> [4, 16, 0].
/// Only a token that starts with a digit counts, so the "4" in the addon's own
/// name is not mistaken for a version.
fn version_numbers(s: &str) -> Option<Vec<u64>> {
    let token = s
        .split(|c: char| c.is_whitespace() || matches!(c, '-' | '_' | '/' | '(' | ')'))
        .filter_map(|t| {
            let t = t.trim().trim_end_matches(".zip").trim_start_matches(['v', 'V']);
            let digits_and_dots = !t.is_empty()
                && t.starts_with(|c: char| c.is_ascii_digit())
                && t.chars().all(|c| c.is_ascii_digit() || c == '.');
            digits_and_dots.then_some(t)
        })
        .next_back()?;
    let parts: Vec<u64> = token.split('.').filter(|p| !p.is_empty()).map(|p| p.parse().unwrap_or(0)).collect();
    (!parts.is_empty()).then_some(parts)
}

/// Is `remote` plainly a later version than `installed`? Anything we cannot
/// read as a version answers no: a wrong "update available" is worse than none.
fn later_version(installed: &str, remote: &str) -> bool {
    match (version_numbers(installed), version_numbers(remote)) {
        (Some(have), Some(there)) => {
            let len = have.len().max(there.len());
            let at = |v: &[u64], i: usize| v.get(i).copied().unwrap_or(0);
            (0..len).find_map(|i| match at(&there, i).cmp(&at(&have, i)) {
                std::cmp::Ordering::Equal => None,
                other => Some(other == std::cmp::Ordering::Greater),
            }).unwrap_or(false)
        }
        _ => false,
    }
}

/// A row we are not allowed to download still gets to say what the author
/// published. Reads the update-check batch that is already in memory: no extra
/// request, nothing written to disk, and never a download link.
fn curse_listing_into(pkg: &mut Package, prerelease: bool) {
    let Some(id) = pkg.curse_id.or(match &pkg.source {
        Some(Source::Curse(c)) => Some(*c),
        _ => None,
    }) else {
        return;
    };
    // The update check's batch is in the cache now: point the row at the exact
    // Forever file, or at the file list with a line saying which one to pick.
    let link = sources::curseforge::link_for(id, pkg.source_url.as_deref(), prerelease);
    let pick = sources::curseforge::PICK_FOREVER;
    if link.exact {
        pkg.note = pkg.note.replace(pick, "").trim_end().to_string();
    } else if !pkg.note.contains(pick) {
        pkg.note = format!("{} {pick}", pkg.note.trim_end()).trim_start().to_string();
    }
    pkg.source_url = Some(link.url);
    let Some(listing) = sources::curseforge::cached_info(id)
        .and_then(|m| sources::curseforge::latest_listing(&m, prerelease))
    else {
        return;
    };
    let installed = pkg
        .installed_version
        .clone()
        .or_else(|| pkg.installed_bundle_version.clone());
    let same = same_release(pkg, installed.as_deref().into_iter(), &listing.version, listing.file_id);
    // CurseForge file ids increase over time. An older listed file (a stable
    // release when the user has a newer beta) is not an update.
    let other_file = listing.file_id.is_some_and(|listed| {
        pkg.installed_curse.iter().any(|f| f.file_id > 0)
            && pkg.installed_curse.iter().all(|f| f.file_id < listed)
    });
    pkg.remote_version = Some(listing.version.clone());
    pkg.remote_prerelease = listing.prerelease;
    if same {
        return;
    }
    match installed.as_deref() {
        Some(have) if other_file || later_version(have, &listing.version) => {
            pkg.status = "curse-update".into();
            pkg.note = format!("{} is on CurseForge; you have {have}. The CurseForge link downloads it.", listing.version);
        }
        Some(have) => pkg.note = format!("CurseForge lists {}; you have {have}.", listing.version),
        None if other_file => {
            pkg.status = "curse-update".into();
            pkg.note = format!("{} is on CurseForge. The CurseForge link downloads it.", listing.version);
        }
        None => pkg.note = format!("CurseForge lists {}.", listing.version),
    }
}

async fn check_all(app: Shared, pkgs: &mut [Package], cat: &Catalog) {
    let mut curse_ids: Vec<u64> = pkgs
        .iter()
        .filter(|p| !p.ignored)
        .filter_map(|p| match &p.source {
            Some(Source::Curse(id)) => Some(*id),
            // Link-only rows join the same batch, so saying what the author
            // published costs no extra request.
            None => p.curse_id,
            _ => None,
        })
        .collect();
    curse_ids.sort_unstable();
    curse_ids.dedup();
    if !curse_ids.is_empty() && sources::curseforge::available() {
        match sources::curseforge::prefetch(&app.client, &curse_ids).await {
            Ok(n) => logi!("curseforge: prefetched {n} of {} addons in one request", curse_ids.len()),
            Err(e) => loge!("curseforge prefetch: {e}"),
        }
    }
    let sem = Arc::new(Semaphore::new(6));
    let mut set = tokio::task::JoinSet::new();
    for (i, p) in pkgs.iter().enumerate() {
        if p.source.is_none() || p.ignored {
            continue;
        }
        let mut p = p.clone();
        let cat = cat.clone();
        let sem = sem.clone();
        let app_ref = app.clone();
        set.spawn(async move {
            let _permit = sem.acquire().await;
            resolve_into(&app_ref, &mut p, &cat).await;
            (i, p)
        });
    }
    while let Some(Ok((i, p))) = set.join_next().await {
        pkgs[i] = p;
    }
    let prerelease = app.state.lock().await.allow_prerelease;
    for p in pkgs.iter_mut().filter(|p| p.status == "curse-only") {
        curse_listing_into(p, prerelease);
    }
}

// ---------------------------------------------------------------- commands

#[derive(Serialize)]
struct Settings {
    version: String,
    build: u32,
    install_path: Option<String>,
    install: Option<WowInstall>,
    allow_prerelease: bool,
    ignored_count: usize,
    state_file: String,
    log_file: String,
    catalog_source: Option<String>,
    catalog_updated: Option<String>,
    catalog_count: usize,
    repo_url: String,
    support_email: String,
    /// `ADDONFORGE_TAB=browse|settings` opens on that tab (screenshots, testing).
    start_tab: Option<String>,
    /// ForeverSVFix is set up on this install (see `wow::svfix_present`).
    svfix: bool,
    /// This build carries the CurseForge API key (search + install from CurseForge).
    has_curse: bool,
    /// Install everything that has an update right after the launch check.
    auto_update: bool,
    /// What a reversible removal is called here: "Recycle Bin" or "Trash".
    recycle_label: String,
    /// Back up WTF automatically before updating.
    backup_before_update: bool,
    /// The game client's version and interface number ("1.60.1", 16001), when
    /// the launcher's .build.info says.
    client_version: Option<String>,
    client_interface: Option<u32>,
}

#[tauri::command]
async fn get_settings(app: State<'_, Shared>) -> Result<Settings, String> {
    let st = app.state.lock().await.clone();
    let install = st.install_path.as_deref().and_then(|p| wow::describe_install(Path::new(p)));
    let client = st.install_path.as_deref().and_then(|p| wow::client_interface(Path::new(p)));
    let cat = app.catalog.lock().await.clone();
    Ok(Settings {
        version: selfupdate::version().into(),
        build: selfupdate::build(),
        install_path: st.install_path.clone(),
        install,
        allow_prerelease: st.allow_prerelease,
        ignored_count: st.ignored.len(),
        state_file: AppState::path().to_string_lossy().to_string(),
        log_file: log::path().to_string_lossy().to_string(),
        catalog_source: cat.as_ref().map(|c| c.1.to_string()),
        catalog_updated: cat.as_ref().map(|c| c.0.updated.clone()),
        catalog_count: cat.as_ref().map(|c| c.0.addons.len()).unwrap_or(0),
        repo_url: REPO_URL.into(),
        support_email: SUPPORT_EMAIL.into(),
        start_tab: std::env::var("ADDONFORGE_TAB").ok().filter(|t| !t.is_empty()),
        svfix: st.install_path.as_deref().map(|p| wow::svfix_present(Path::new(p))).unwrap_or(false),
        has_curse: sources::curseforge::available(),
        auto_update: st.auto_update,
        backup_before_update: !st.skip_auto_backup,
        client_version: client.as_ref().map(|c| c.0.clone()),
        client_interface: client.map(|c| c.1),
        recycle_label: recycle::label().into(),
    })
}

/// Every saved setting change goes through here: take the settings lock, reload
/// the file from disk, apply the change, save, then refresh this copy's view.
/// A second copy of the app cannot overwrite a change made in between.
async fn change_settings<R>(app: &App, change: impl FnOnce(&mut AppState) -> R) -> Result<R, String> {
    let lock = tokio::task::spawn_blocking(AppState::lock_settings).await.map_err(err)?.map_err(err)?;
    let mut fresh = AppState::load();
    let out = change(&mut fresh);
    fresh.save().map_err(err)?;
    *app.state.lock().await = fresh;
    drop(lock);
    Ok(out)
}

async fn change_install_settings(app: &App, install: &str, change: impl FnOnce(&mut AppState)) -> Result<(), String> {
    change_settings(app, |st| st.change_install(install, change)).await
}

#[tauri::command]
async fn find_installs(app: State<'_, Shared>) -> Result<Vec<WowInstall>, String> {
    let found = tokio::task::spawn_blocking(wow::find_installs).await.map_err(err)?;
    if app.state.lock().await.install_path.is_none() {
        if let Some(f) = preferred_forever(&found) {
            let path = f.path.clone();
            change_settings(&app, |st| {
                if st.install_path.is_none() {
                    st.select_install(path.clone());
                }
            })
            .await?;
            logi!("auto-selected install {}", path);
        }
    }
    Ok(found)
}

fn folder_name(path: &str) -> String {
    Path::new(path).file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// The live `_forever_` client beats the beta folder when both are present
/// (from 4 Nov 2026 most people will have both for a while).
fn preferred_forever(found: &[WowInstall]) -> Option<&WowInstall> {
    let forever = found.iter().filter(|i| i.flavor == "forever");
    forever.clone().find(|i| folder_name(&i.path) == "_forever_").or_else(|| forever.clone().next())
}

/// The managed folder is still the beta one and a live `_forever_` client
/// exists beside it: its path, unless the user already said "not now" for it.
#[tauri::command]
async fn live_folder_hint(app: State<'_, Shared>) -> Result<Option<String>, String> {
    let (current, dismissed) = {
        let st = app.state.lock().await;
        (st.install_path.clone(), st.dismissed_live_hint.clone())
    };
    let Some(current) = current else { return Ok(None) };
    if folder_name(&current) != "_classic_beta_" {
        return Ok(None);
    }
    let found = tokio::task::spawn_blocking(wow::find_installs).await.map_err(err)?;
    Ok(found
        .iter()
        .filter(|i| i.flavor == "forever" && folder_name(&i.path) == "_forever_")
        .map(|i| i.path.clone())
        .find(|p| dismissed.as_deref() != Some(p.as_str())))
}

#[tauri::command]
async fn dismiss_live_hint(app: State<'_, Shared>, path: String) -> Result<(), String> {
    change_settings(&app, |st| st.dismissed_live_hint = Some(path)).await
}

#[derive(Serialize)]
struct BackupResult {
    path: String,
    files: u64,
    bytes: u64,
}

/// Zip `<install>\WTF` into Documents\AddonForge backups. Read-only on WTF.
#[tauri::command]
async fn backup_wtf(app: State<'_, Shared>) -> Result<BackupResult, String> {
    do_backup(&app).await
}

async fn do_backup(app: &App) -> Result<BackupResult, String> {
    make_backup(app, false).await
}

/// One automatic backup per update round: Update all runs several updates in
/// parallel and only the first one inside this window makes a backup.
const AUTO_BACKUP_GAP_SECS: u64 = 15 * 60;
/// Automatic backups kept; older ones are deleted. Manual backups are never touched.
const AUTO_BACKUPS_KEPT: usize = 5;

/// Zip WTF before an update unless the user switched it off. Never blocks the
/// update: an update does not touch WTF, so a failed backup is logged and the
/// update goes ahead. Returns the archive path when one was made.
async fn auto_backup(app: &App) -> Option<String> {
    let now = state::now_secs();
    // Claim the round atomically (the settings file lock serialises parallel updates).
    let claimed = change_settings(app, |st| {
        if st.skip_auto_backup || now.saturating_sub(st.last_auto_backup) < AUTO_BACKUP_GAP_SECS {
            return false;
        }
        st.last_auto_backup = now;
        true
    })
    .await
    .unwrap_or(false);
    if !claimed {
        return None;
    }
    match make_backup(app, true).await {
        Ok(b) => {
            if let Some(dir) = Path::new(&b.path).parent() {
                prune_auto_backups(dir, AUTO_BACKUPS_KEPT);
            }
            Some(b.path)
        }
        Err(e) => {
            logi!("automatic WTF backup skipped: {e}");
            None
        }
    }
}

fn is_auto_backup(name: &str) -> bool {
    name.starts_with("WTF-") && name.contains("-auto-") && name.ends_with(".zip")
}

/// Delete all but the newest `keep` automatic backups (names sort by time).
fn prune_auto_backups(dir: &Path, keep: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut autos: Vec<PathBuf> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.file_name().and_then(|n| n.to_str()).is_some_and(is_auto_backup))
        .collect();
    autos.sort_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
    let excess = autos.len().saturating_sub(keep);
    for old in autos.into_iter().take(excess) {
        match std::fs::remove_file(&old) {
            Ok(()) => logi!("removed old automatic backup {}", old.display()),
            Err(e) => loge!("could not remove {}: {e}", old.display()),
        }
    }
}

async fn make_backup(app: &App, auto: bool) -> Result<BackupResult, String> {
    let install = current_install(app).await?;
    let src = Path::new(&install).join("WTF");
    if !src.is_dir() {
        return Err("No WTF folder in the game folder yet (start WoW once first)".into());
    }
    let mut flavor = folder_name(&install).trim_matches('_').to_string();
    if auto {
        flavor.push_str("-auto");
    }
    let stamp = chrono_stamp();
    let dir = dirs::document_dir().unwrap_or_else(|| AppState::dir()).join("AddonForge backups");
    // Never overwrite an earlier backup from the same minute.
    let mut dest = dir.join(format!("WTF-{flavor}-{stamp}.zip"));
    let mut n = 2;
    while dest.exists() {
        dest = dir.join(format!("WTF-{flavor}-{stamp}-{n}.zip"));
        n += 1;
    }
    let d2 = dest.clone();
    let s = tokio::task::spawn_blocking(move || backup::zip_dir(&src, &d2)).await.map_err(err)?.map_err(err)?;
    logi!("backed up WTF to {} ({} files)", dest.display(), s.files);
    Ok(BackupResult { path: dest.to_string_lossy().to_string(), files: s.files, bytes: s.bytes })
}

/// `YYYYMMDD-HHMM` local-ish (UTC) stamp without pulling in a date crate.
fn chrono_stamp() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let days = secs / 86400;
    let (h, m) = ((secs % 86400) / 3600, (secs % 3600) / 60);
    // Civil-from-days (Howard Hinnant), good for any date we will see.
    let z = days as i64 + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    format!("{y:04}{mo:02}{d:02}-{h:02}{m:02}")
}

#[tauri::command]
async fn open_backups_folder() -> Result<String, String> {
    let dir = dirs::document_dir().unwrap_or_else(|| AppState::dir()).join("AddonForge backups");
    std::fs::create_dir_all(&dir).map_err(err)?;
    tauri_plugin_opener::open_path(&dir, None::<&str>).map_err(err)?;
    Ok(dir.to_string_lossy().to_string())
}

#[tauri::command]
async fn set_install_path(app: State<'_, Shared>, path: String) -> Result<WowInstall, String> {
    let p = std::path::absolute(path.trim()).map_err(err)?;
    let info = wow::describe_install(&p)
        .ok_or_else(|| "That folder doesn't look like a WoW product folder (expected e.g. _forever_ or _classic_beta_ with Interface/AddOns inside)".to_string())?;
    let path = info.path.clone();
    change_settings(&app, |st| st.select_install(path)).await?;
    logi!("install set to {}", info.path);
    Ok(info)
}

#[tauri::command]
async fn set_prefs(
    app: State<'_, Shared>,
    allow_prerelease: Option<bool>,
    auto_update: Option<bool>,
    backup_before_update: Option<bool>,
) -> Result<(), String> {
    change_settings(&app, |st| {
        if let Some(v) = backup_before_update {
            st.skip_auto_backup = !v;
            logi!("backup_before_update = {v}");
        }
        if let Some(v) = allow_prerelease {
            st.allow_prerelease = v;
            logi!("allow_prerelease = {v}");
        }
        if let Some(v) = auto_update {
            st.auto_update = v;
            logi!("auto_update = {v}");
        }
    })
    .await
}

#[tauri::command]
async fn set_pin(app: State<'_, Shared>, key: String, pinned: bool) -> Result<(), String> {
    change_settings(&app, |st| {
        if pinned {
            st.pinned.insert(key);
        } else {
            st.pinned.remove(&key);
        }
    })
    .await
}

#[tauri::command]
async fn set_ignore(app: State<'_, Shared>, key: String, ignored: bool) -> Result<(), String> {
    change_settings(&app, |st| {
        if ignored {
            st.ignored.insert(key);
        } else {
            st.ignored.remove(&key);
        }
    })
    .await
}

async fn current_install(app: &App) -> Result<String, String> {
    let st = app.state.lock().await;
    st.install_path
        .clone()
        .ok_or_else(|| "No WoW install selected yet".to_string())
}

async fn scan_packages(app: &App) -> Result<Vec<Package>, String> {
    let st = app.state.lock().await.clone();
    scan_game(app, &st).await
}

// Keep the selected folder, its ownership records and any resulting update
// together even if another copy changes the selection during an async command.
async fn scan_game(app: &App, st: &AppState) -> Result<Vec<Package>, String> {
    let install = st.install_path.as_deref().ok_or("No WoW install selected yet")?;
    let cat = catalog_cached(app).await;
    let target = install.to_string();
    let held_db = st.held_questie_db();
    let (folders, flavor, client) = tokio::task::spawn_blocking(move || {
        let root = Path::new(&target);
        let flavor = wow::describe_install(root).map(|i| i.flavor).unwrap_or_default();
        (scan_with_matches(&target, held_db), flavor, wow::client_interface(root).map(|c| c.1))
    })
    .await
    .map_err(err)?;
    let mut pkgs = build_packages(st, &cat, &folders);
    mark_wrong_edition(&mut pkgs, &folders, &flavor, client);
    for p in &mut pkgs {
        p.installed_curse = installed_curse_files(install, p);
    }
    Ok(pkgs)
}

/// The installed file of a CurseForge row: of those the primary folder is found
/// in, the ones that hold the most of the row's folders. If the primary folder
/// matched nothing (edited, say), the other folders' files give version names
/// but no exact file. What AddonForge installed has its version name on record,
/// so there only an exact file adds anything.
fn installed_curse_files(install: &str, pkg: &Package) -> Vec<sources::curseforge::InstalledFile> {
    let Some(Source::Curse(id)) = pkg.source else { return Vec::new() };
    let files = |folder: &str| {
        let mut found = sources::curseforge::folder_files(install, folder);
        found.retain(|f| f.mod_id == id && (!pkg.managed || f.file_id > 0));
        found
    };
    let all: Vec<_> = pkg.folders.iter().map(|f| files(f)).collect();
    let covered = |file: &sources::curseforge::InstalledFile| all.iter().filter(|found| found.contains(file)).count();
    let mut primary = files(&pkg.primary_folder);
    let most = primary.iter().map(covered).max().unwrap_or(0);
    primary.retain(|f| covered(f) == most);
    if primary.is_empty() {
        if pkg.managed {
            return Vec::new();
        }
        return all.into_iter().flatten()
            .map(|f| sources::curseforge::InstalledFile { file_id: 0, ..f })
            .collect();
    }
    primary
}

/// Which folders an update check fingerprints: those that need to be told which
/// project they are, and those of CurseForge rows, which only need their
/// installed file. That includes our own installs: their records keep no file id.
fn fingerprint_targets(pkgs: &[Package]) -> (Vec<String>, Vec<String>) {
    let (mut discover, mut known) = (Vec::new(), Vec::new());
    for p in pkgs {
        let unknown = p.source.is_none() && p.curse_id.is_none() && p.status != "link-only" && !p.managed && !p.ignored;
        let has = |name: &str| p.folders.iter().any(|f| f.eq_ignore_ascii_case(name));
        // Questie moves to CurseForge once its database is matched there, which
        // may only happen in this same request.
        let curse = matches!(p.source, Some(Source::Curse(_)))
            || (!p.managed && p.curse_id.is_some() && has("Questie"));
        for f in &p.folders {
            // QuestieDB too, unless we installed it: CurseForge ships it separately.
            if unknown || (!p.managed && f.eq_ignore_ascii_case("QuestieDB")) {
                discover.push(f.clone());
            } else if curse && !p.ignored {
                known.push(f.clone());
            }
        }
    }
    (discover, known)
}

/// Folders with no CurseForge id of their own get the one their fingerprint
/// matched (issue #8: addons installed by the CurseForge app rarely carry
/// `X-Curse-Project-ID`). A held QuestieDB stays separate when the in-memory
/// match is absent, including during placement before the first update check.
fn scan_with_matches(install: &str, held_db: Option<u64>) -> Vec<AddonFolder> {
    let mut folders = wow::scan_addons(Path::new(install));
    // A saved hold takes precedence over a later fingerprint for the whole bundle.
    if let Some(id) = held_db {
        for db in folders.iter_mut().filter(|f| f.curse.is_none() && f.folder.eq_ignore_ascii_case("QuestieDB")) {
            db.curse = Some(id);
        }
    }
    apply_matches(&mut folders, |f| sources::curseforge::folder_match(install, f));
    folders
}

fn apply_matches(folders: &mut [AddonFolder], lookup: impl Fn(&str) -> Option<sources::curseforge::FolderMatch>) {
    for f in folders.iter_mut().filter(|f| f.curse.is_none()) {
        if let Some(m) = lookup(&f.folder) {
            f.curse = Some(m.mod_id);
        }
    }
}

/// Before an update check: fingerprint the folders CurseForge can tell us
/// about (`fingerprint_targets`) and ask it about all of them in ONE request.
async fn refresh_fingerprints(app: &App) {
    if !sources::curseforge::available() {
        return;
    }
    let cat = catalog_cached(app).await;
    let st = app.state.lock().await.clone();
    let Some(install) = st.install_path.clone() else { return };
    let dir = addons_dir(&install);
    let root = PathBuf::from(&install);
    let (discover, known) = tokio::task::spawn_blocking(move || {
        let folders = wow::scan_addons(&root);
        let (discover, known) = fingerprint_targets(&build_packages(&st, &cat, &folders));
        let hash = |names: Vec<String>| -> Vec<(String, u32)> {
            names.into_iter()
                .filter_map(|f| fingerprint::folder_fingerprint(&dir.join(&f)).map(|fp| (f, fp)))
                .collect()
        };
        (hash(discover), hash(known))
    })
    .await
    .unwrap_or_default();
    if discover.is_empty() && known.is_empty() {
        return;
    }
    match sources::curseforge::match_fingerprints(&app.client, &install, &discover, &known).await {
        Ok(n) => logi!("curseforge: fingerprints matched {n} of {} unknown folders ({} known ones asked too)", discover.len(), known.len()),
        Err(e) => loge!("curseforge fingerprints: {e}"),
    }
}

#[tauri::command]
async fn preview_zip(app: State<'_, Shared>, path: String) -> Result<serde_json::Value, String> {
    let install = current_install(&app).await?;
    let addons = addons_dir(&install);
    let zip_name = Path::new(&path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let (plan, tocs) = tokio::task::spawn_blocking(move || install::preview_local_zip(Path::new(&path), &addons))
        .await.map_err(err)?.map_err(err)?;
    // Is the download for the selected game? A Retail-only zip in a Forever
    // folder installs fine and then shows as Incompatible in the game.
    let flavor = wow::describe_install(Path::new(&install)).map(|i| i.flavor).unwrap_or_default();
    let client = wow::client_interface(Path::new(&install));
    let game = match (&client, flavor.as_str()) {
        (Some((v, _)), "forever") => format!("WoW: Forever {v}"),
        (None, "forever") => "WoW: Forever".to_string(),
        (Some((v, _)), _) => format!("this game ({v})"),
        (None, _) => "this game".to_string(),
    };
    let wrong: Vec<serde_json::Value> = tocs
        .iter()
        .filter(|af| wow::fits_game(af, &flavor, client.as_ref().map(|c| c.1)) == Some(false))
        .map(|af| {
            let mut made_for: Vec<String> = Vec::new();
            for n in &af.interfaces {
                let label = format!("{} {}", wow::edition_name(*n), wow::interface_version(*n));
                if !made_for.contains(&label) {
                    made_for.push(label);
                }
            }
            serde_json::json!({ "folder": af.folder, "made_for": made_for })
        })
        .collect();
    if !wrong.is_empty() {
        logi!("zip preview {zip_name}: {} folder(s) not for {game}", wrong.len());
    }
    Ok(serde_json::json!({ "plan": plan, "install": install, "game": game, "wrong_edition": wrong }))
}

#[tauri::command]
async fn install_zip(app: State<'_, Shared>, path: String, install: String, plan: install::ZipPlan) -> Result<(), String> {
    if current_install(&app).await? != install { return Err("The selected game changed. Preview the ZIP again.".into()); }
    let target = install.clone();
    // Held until the records are saved, so another copy can't act on old ones.
    let (lock, placed, folders) = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        let addons = addons_dir(&target);
        let lock = install::lock_addons(&addons)?;
        let placed = install::install_local_zip_locked(Path::new(&path), &addons, &plan)?;
        Ok((lock, placed, wow::scan_addons(Path::new(&target))))
    }).await.map_err(err)?.map_err(err)?;
    change_install_settings(&app, &install, move |st| record_local_zip(st, &placed, &folders)).await?;
    drop(lock);
    Ok(())
}

#[tauri::command]
async fn scan(app: State<'_, Shared>) -> Result<Vec<Package>, String> {
    let pkgs = scan_packages(&app).await?;
    remember_curse_holds(&app, &pkgs).await;
    Ok(pkgs)
}

/// Fingerprint matches are lost when the app closes, so save what they and the
/// TOCs say about held addons: which one is QuestieDB, and which can't be.
async fn remember_curse_holds(app: &App, pkgs: &[Package]) {
    let elsewhere: Vec<String> = pkgs.iter()
        .filter(|p| (p.pinned || p.ignored) && !p.folders.iter().any(|f| f.eq_ignore_ascii_case("QuestieDB")))
        .map(|p| p.key.clone()).collect();
    let mut st = app.state.lock().await.clone();
    let db = st.install_path.as_deref().and_then(|p| sources::curseforge::folder_match(p, "QuestieDB")).map(|m| m.mod_id);
    let new_db = db.is_some_and(|id| st.held(&format!("curse:{id}"))) && st.held_questie_db().is_none();
    if st.note_curse_holds(&elsewhere) || new_db {
        if let Err(e) = change_settings(app, |st| st.note_curse_holds(&elsewhere)).await {
            loge!("could not save which addons are held: {e}");
        }
    }
}

#[tauri::command]
async fn check_updates(app: State<'_, Shared>) -> Result<Vec<Package>, String> {
    refresh_fingerprints(&app).await;
    let mut pkgs = scan_packages(&app).await?;
    remember_curse_holds(&app, &pkgs).await;
    let cat = catalog_cached(&app).await;
    check_all(app.inner().clone(), &mut pkgs, &cat).await;
    let n = pkgs.iter().filter(|p| p.status == "update").count();
    logi!("check: {} packages, {} updates", pkgs.len(), n);
    Ok(pkgs)
}

async fn install_from(
    app: &App,
    st: &AppState,
    key: &str,
    src: &Source,
    asset_hint: Option<&str>,
    allow_non_forever: bool,
) -> Result<Installed, String> {
    install_reporting(app, st, key, src, asset_hint, allow_non_forever).await.map(|(rec, _)| rec)
}

/// Install, then hand the UI the refreshed row plus any helper scripts the
/// safety scan left out, so it can say so.
async fn install_package(
    app: &App,
    st: &AppState,
    key: &str,
    src: &Source,
    asset_hint: Option<&str>,
    allow_non_forever: bool,
) -> Result<Package, String> {
    let (_, skipped) = install_reporting(app, st, key, src, asset_hint, allow_non_forever).await?;
    let mut p = refreshed(app, st, key).await?;
    p.skipped = skipped;
    Ok(p)
}

/// `install_from`, also returning the helper scripts left out of the zip.
async fn install_reporting(
    app: &App,
    st: &AppState,
    key: &str,
    src: &Source,
    asset_hint: Option<&str>,
    allow_non_forever: bool,
) -> Result<(Installed, Vec<String>), String> {
    let install = st.install_path.as_deref().ok_or("No WoW install selected yet")?;
    if current_install(app).await? != install {
        return Err("The selected game changed. Rescan before installing.".into());
    }
    let addons = addons_dir(install);
    let cat = catalog_cached(app).await;
    check_catalog_download(&cat, src)?;
    let entry = entry_for_source(&cat, key, src);
    let opts = ResolveOpts {
        asset_hint,
        wago_key: None,
        prerelease: st.allow_prerelease,
    };
    let remote = sources::resolve(&app.client, src, opts).await.map_err(err)?;
    let vouched = entry.and_then(|e| e.forever);
    // A source archive says nothing about flavours (forever = None); then the
    // catalogue's own verdict stands in for it.
    let not_forever = remote.forever == Some(false) || (remote.forever.is_none() && vouched == Some(false));
    if not_forever && !allow_non_forever && vouched != Some(true) {
        return Err("NOT_FOREVER".into());
    }
    // CurseForge's download links stay out of the log: nothing from its API but the
    // installed version is kept on disk.
    let shown_url = if matches!(src, Source::Curse(_)) { "(CurseForge download)" } else { remote.download_url.as_str() };
    logi!("install {key} from {} {} -> {shown_url}", src.label(), remote.version);
    // Staged outside the addons folder: the install lock and recovery never touch it.
    let tmp = state::AppState::dir().join("downloads");
    let zip = install::download(&app.client, &remote.download_url, &tmp, &remote.filename)
        .await
        .map_err(|e| {
            loge!("download {key}: {e}");
            e.to_string()
        })?;
    // From here to the saved state, the addons lock is held and the owners are read
    // from disk, so another copy of the app cannot change them in between.
    let lock = {
        let addons = addons.clone();
        tokio::task::spawn_blocking(move || install::lock_addons(&addons))
            .await
            .map_err(err)?
            .map_err(err)?
    };
    let (package_key, source) = (key.to_string(), src.clone());
    let target = install.to_string();
    let placed = tokio::task::spawn_blocking(move || {
        let fresh = AppState::load();
        place_package_locked(&zip, &target, &fresh, &cat, &package_key, &source)
    })
        .await
        .map_err(err)?
        .map_err(|e| {
            loge!("place {key}: {e}");
            e.to_string()
        })?;
    let rec = Installed {
        source: src.kind().into(),
        source_id: src.id(),
        version: remote.version.clone(),
        folders: placed.folders,
        installed_at: state::now_secs(),
    };
    let (key_owned, rec_saved) = (key.to_string(), rec.clone());
    change_install_settings(app, install, move |st| {
        record_placement(st, &key_owned, &rec_saved, placed.questie_trace_marker);
    }).await?;
    drop(lock);
    logi!("installed {key} {} ({} folders)", rec.version, rec.folders.len());
    Ok((rec, placed.skipped))
}

async fn refreshed(app: &App, original: &AppState, key: &str) -> Result<Package, String> {
    let st = app.state.lock().await.clone();
    if st.install_path != original.install_path {
        return Err("Installed in the previous game folder. Rescan the selected game.".into());
    }
    let cat = catalog_cached(app).await;
    let mut pkgs = scan_game(app, &st).await?;
    let mut p = pkgs
        .drain(..)
        .find(|p| p.key == key)
        .ok_or_else(|| "Installed, but its folders didn't show up on rescan".to_string())?;
    resolve_into(app, &mut p, &cat).await;
    Ok(p)
}

#[tauri::command]
async fn update_package(
    app: State<'_, Shared>,
    key: String,
    allow_non_forever: Option<bool>,
) -> Result<Package, String> {
    let st = app.state.lock().await.clone();
    let pkgs = scan_game(&app, &st).await?;
    let pkg = pkgs
        .into_iter()
        .find(|p| p.key == key)
        .ok_or_else(|| "Addon not found on disk any more".to_string())?;
    let src = pkg.source.clone().ok_or_else(|| "This addon has no update source".to_string())?;
    let cat = catalog_cached(&app).await;
    let (hint, _) = entry_hint(&cat, &pkg);
    auto_backup(&app).await;
    install_package(&app, &st, &key, &src, hint.as_deref(), allow_non_forever.unwrap_or(false)).await
}

#[derive(Serialize, Clone)]
struct CatalogRow {
    #[serde(flatten)]
    entry: CatalogEntry,
    installed: bool,
    key: String,
    downloads: Option<u64>,
    updated_at: Option<String>,
    stat_source: Option<String>,
}

fn installed_catalog_ids(packages: Vec<Package>) -> Vec<String> {
    packages.into_iter().filter_map(|p| p.catalog_id).collect()
}

/// CurseForge's all-time download counts for catalogue entries that have a
/// CurseForge id, so "Most downloaded" ranks them alongside CurseForge's own
/// rows. One batched request (cached in memory for a few minutes, like every
/// CurseForge answer); nothing is written to disk.
#[tauri::command]
async fn catalog_curse_downloads(app: State<'_, Shared>) -> Result<HashMap<String, u64>, String> {
    if !sources::curseforge::available() {
        return Ok(HashMap::new());
    }
    let cat = catalog_cached(&app).await;
    let mut ids: Vec<u64> = cat.addons.iter().filter_map(|e| e.curse).collect();
    ids.sort_unstable();
    ids.dedup();
    if let Err(e) = sources::curseforge::prefetch(&app.client, &ids).await {
        loge!("curseforge catalogue counts: {e}");
    }
    Ok(cat
        .addons
        .iter()
        .filter_map(|e| {
            let m = sources::curseforge::cached_info(e.curse?)?;
            Some((e.id.clone(), m.download_count))
        })
        .collect())
}

/// Where each link-only catalogue entry's CurseForge link should go: the
/// exact Forever file when CurseForge's record is cached (it is after
/// `catalog_curse_downloads`), else the file list. No request of its own.
#[tauri::command]
async fn catalog_curse_links(app: State<'_, Shared>) -> Result<HashMap<String, sources::curseforge::GetLink>, String> {
    let cat = catalog_cached(&app).await;
    let prerelease = app.state.lock().await.allow_prerelease;
    let curse_usable = sources::curseforge::available();
    Ok(cat
        .addons
        .iter()
        .filter(|e| e.curse.is_some() && e.github.is_none() && e.wowi.is_none() && e.tukui.is_none() && (e.curse_locked || !curse_usable))
        .map(|e| (e.id.clone(), sources::curseforge::link_for(e.curse.unwrap(), e.url.as_deref(), prerelease)))
        .collect())
}

#[tauri::command]
async fn catalog_list(app: State<'_, Shared>, refresh: Option<bool>) -> Result<Vec<CatalogRow>, String> {
    if refresh.unwrap_or(false) {
        *app.catalog.lock().await = None;
        *app.stats.lock().await = None;
    }
    let cat = catalog_cached(&app).await;
    let stats = stats_cached(&app).await;
    let installed_ids = scan_packages(&app).await.map(installed_catalog_ids).unwrap_or_default();
    Ok(cat
        .addons
        .into_iter()
        .map(|e| {
            let key = format!("cat:{}", e.id);
            let st = stats.entries.get(&e.id);
            CatalogRow {
                installed: installed_ids.contains(&e.id),
                key,
                downloads: st.and_then(|s| s.downloads),
                updated_at: st.and_then(|s| s.updated_at.clone()),
                stat_source: st.map(|s| s.source.clone()).filter(|s| !s.is_empty()),
                entry: e,
            }
        })
        .collect())
}

#[derive(Serialize, Clone)]
struct BundleAddon {
    id: String,
    name: String,
    desc: String,
    installable: bool,
    needs_key: bool,
    installed: bool,
    forever: Option<bool>,
}

#[derive(Serialize, Clone)]
struct BundleView {
    id: String,
    name: String,
    desc: String,
    note: String,
    addons: Vec<BundleAddon>,
}

#[tauri::command]
async fn bundles(app: State<'_, Shared>) -> Result<Vec<BundleView>, String> {
    let cat = catalog_cached(&app).await;
    let installed_ids = scan_packages(&app).await.map(installed_catalog_ids).unwrap_or_default();
    Ok(cat
        .bundles
        .iter()
        .map(|b| BundleView {
            id: b.id.clone(),
            name: b.name.clone(),
            desc: b.desc.clone(),
            note: b.note.clone(),
            addons: b
                .addons
                .iter()
                .filter_map(|id| cat.addons.iter().find(|e| &e.id == id))
                .map(|e| {
                    let direct = e.github.is_some()
                        || e.wowi.is_some()
                        || e.tukui.is_some()
                        || (e.curse.is_some() && !e.curse_locked && sources::curseforge::available());
                    BundleAddon {
                        id: e.id.clone(),
                        name: e.name.clone(),
                        desc: e.desc.clone(),
                        installable: direct,
                        needs_key: false,
                        installed: installed_ids.contains(&e.id),
                        forever: e.forever,
                    }
                })
                .collect(),
        })
        .collect())
}

/// Icons for installed packages: own icon file, else GitHub avatar, else none.
#[tauri::command]
async fn package_icons(app: State<'_, Shared>, keys: Vec<String>) -> Result<HashMap<String, String>, String> {
    let install = current_install(&app).await?;
    let pkgs = scan_packages(&app).await?;
    let mut out = HashMap::new();
    for p in pkgs.into_iter().filter(|p| keys.contains(&p.key)) {
        let mut icon = None;
        if let Some(tex) = &p.icon_texture {
            let (inst, tex2) = (install.clone(), tex.clone());
            icon = icon_cached(&app, format!("local:{inst}|{tex2}"), async move {
                tokio::task::spawn_blocking(move || icons::local_icon(Path::new(&inst), &tex2)).await.ok().flatten()
            })
            .await;
        }
        if icon.is_none() {
            if let Some(Source::Github(repo)) = &p.source {
                if let Some(url) = icons::github_avatar_url(repo) {
                    let (c, u) = (app.client.clone(), url.clone());
                    icon = icon_cached(&app, format!("url:{url}"), async move { icons::remote_icon(&c, &u).await }).await;
                }
            }
        }
        if let Some(i) = icon {
            out.insert(p.key, i);
        }
    }
    Ok(out)
}

/// Icons for catalogue entries: explicit `icon` URL, else GitHub avatar.
#[tauri::command]
async fn catalog_icons(app: State<'_, Shared>, ids: Vec<String>) -> Result<HashMap<String, String>, String> {
    let cat = catalog_cached(&app).await;
    let mut out = HashMap::new();
    for e in cat.addons.iter().filter(|e| ids.contains(&e.id)) {
        let url = e
            .icon
            .clone()
            .or_else(|| e.github.as_deref().and_then(icons::github_avatar_url));
        let Some(url) = url else { continue };
        let (c, u) = (app.client.clone(), url.clone());
        if let Some(i) = icon_cached(&app, format!("url:{url}"), async move { icons::remote_icon(&c, &u).await }).await {
            out.insert(e.id.clone(), i);
        }
    }
    Ok(out)
}

/// Longer description + preview image for the details window. GitHub only
/// for now (README excerpt and its first screenshot); other sources return
/// nothing and the UI shows the catalogue description and a link.
#[tauri::command]
async fn addon_details(app: State<'_, Shared>, id: String, curse: Option<u64>) -> Result<icons::Details, String> {
    let cat = catalog_cached(&app).await;
    let entry = cat.addons.iter().find(|e| e.id == id);
    if let Some(repo) = entry.and_then(|e| e.github.as_ref()) {
        return Ok(icons::github_details(&app.client, repo).await);
    }
    // CurseForge: the catalogue's id, else the one the installed row carries.
    let Some(curse) = entry.and_then(|e| e.curse).or(curse) else { return Ok(icons::Details::default()) };
    if !sources::curseforge::available() {
        return Ok(icons::Details::default());
    }
    let prerelease = app.state.lock().await.allow_prerelease;
    match sources::curseforge::changelog(&app.client, curse, prerelease).await {
        Ok(Some(c)) => Ok(curse_details(c)),
        Ok(None) => Ok(icons::Details::default()),
        Err(e) => {
            logi!("CurseForge changelog for {curse}: {e}");
            Ok(icons::Details::default())
        }
    }
}

fn curse_details(c: sources::curseforge::Changelog) -> icons::Details {
    let text = icons::release_notes(&sources::curseforge::changelog_text(&c.html));
    icons::Details {
        summary: Some(c.summary).filter(|s| !s.is_empty()),
        image: None,
        changelog: Some(text).filter(|t| !t.is_empty()),
        changelog_version: Some(c.version).filter(|v| !v.is_empty()),
    }
}

/// One CurseForge search result, trimmed to what the Find addons list shows.
#[derive(Serialize, Clone)]
struct CurseRow {
    id: u64,
    name: String,
    summary: String,
    authors: String,
    /// CurseForge's first category for the project, for the list's Category column.
    category: String,
    downloads: u64,
    url: String,
    /// False when the author only distributes through CurseForge's own app.
    installable: bool,
    /// Catalogue id when this project is already listed (so its row is preferred).
    catalog_id: Option<String>,
    installed: bool,
}

#[derive(Serialize, Clone)]
struct CurseSearch {
    rows: Vec<CurseRow>,
    /// How many Forever addons CurseForge has for this query (all of them when empty).
    total: u64,
}

/// One page (50) of CurseForge's Forever addons: text filter (empty = all),
/// sort, category id, offset. Results live in memory only.
#[tauri::command]
async fn curse_search(
    app: State<'_, Shared>,
    query: String,
    sort: Option<String>,
    category: Option<u64>,
    index: Option<u32>,
) -> Result<CurseSearch, String> {
    if !sources::curseforge::available() {
        return Err("CurseForge isn't available in this build".into());
    }
    let page = sources::curseforge::Page {
        query,
        sort: sources::curseforge::Sort::parse(sort.as_deref().unwrap_or("")),
        category,
        index: index.unwrap_or(0),
        limit: 50,
    };
    let (mods, total) = sources::curseforge::search_page(&app.client, &page).await.map_err(err)?;
    let cat = catalog_cached(&app).await;
    let st = app.state.lock().await.clone();
    let have: Vec<Package> = scan_packages(&app).await.unwrap_or_default();
    let rows: Vec<CurseRow> = mods
        .into_iter()
        .map(|m| {
            let entry = cat.addons.iter().find(|e| e.curse == Some(m.id));
            let installable = matches!(
                sources::curseforge::pick_file(&m, st.allow_prerelease),
                sources::curseforge::Pick::Ready(_) | sources::curseforge::Pick::NeedsFile(_)
            );
            let installed = have.iter().any(|p| {
                p.curse_id == Some(m.id)
                    || matches!(&p.source, Some(Source::Curse(c)) if *c == m.id)
                    || entry.map(|e| p.catalog_id.as_deref() == Some(e.id.as_str())).unwrap_or(false)
            });
            CurseRow {
                id: m.id,
                name: m.name.clone(),
                summary: m.summary.clone(),
                authors: m.authors.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", "),
                category: m.categories.first().map(|c| c.name.clone()).unwrap_or_default(),
                downloads: m.download_count,
                // Rows we can't install link to the exact Forever file, not the
                // project page whose main Download button is often Retail.
                url: if installable {
                    if m.links.website_url.is_empty() { sources::curseforge::project_url(m.id) } else { m.links.website_url.clone() }
                } else {
                    sources::curseforge::get_link(&m, st.allow_prerelease)
                        .unwrap_or_else(|| sources::curseforge::fallback_link(m.id, Some(&m.links.website_url)))
                        .url
                },
                installable,
                catalog_id: entry.map(|e| e.id.clone()),
                installed,
            }
        })
        .collect();
    Ok(CurseSearch { rows, total })
}

/// Install a CurseForge project by id (from search). Catalogue entries that
/// carry the same id keep their catalogue identity.
#[tauri::command]
async fn install_curse(
    app: State<'_, Shared>,
    id: u64,
    allow_non_forever: Option<bool>,
) -> Result<Package, String> {
    if !sources::curseforge::available() {
        return Err("CurseForge isn't available in this build".into());
    }
    let cat = catalog_cached(&app).await;
    let st = app.state.lock().await.clone();
    let src = Source::Curse(id);
    let key = key_for_source(&cat, &st, &src, None);
    install_package(&app, &st, &key, &src, None, allow_non_forever.unwrap_or(false)).await
}

/// The source the user picked in the Find addons row ("github", "curse",
/// "wago", "wowi", "tukui"), checked against what the entry actually offers.
fn chosen_source(e: &CatalogEntry, kind: &str) -> Result<Source, String> {
    let missing = || format!("{kind} isn't listed as a source for {}", e.name);
    match kind {
        "github" => e.github.clone().map(Source::Github).ok_or_else(missing),
        "curse" => {
            if !sources::curseforge::available() {
                return Err("CurseForge isn't available in this build".into());
            }
            if e.curse_locked {
                return Err(format!("{}'s author only distributes it through CurseForge's own app", e.name));
            }
            e.curse.map(Source::Curse).ok_or_else(missing)
        }
        "wago" => Err("Wago isn't a source any more: its updater keys are Patreon-only".into()),
        "wowi" => e.wowi.map(Source::Wowi).ok_or_else(missing),
        "tukui" => e.tukui.clone().map(Source::Tukui).ok_or_else(missing),
        other => Err(format!("Unknown source {other}")),
    }
}

#[tauri::command]
async fn install_catalog(
    app: State<'_, Shared>,
    id: String,
    allow_non_forever: Option<bool>,
    source: Option<String>,
) -> Result<Package, String> {
    let cat = catalog_cached(&app).await;
    let e = cat
        .addons
        .iter()
        .find(|e| e.id == id)
        .cloned()
        .ok_or_else(|| "Not in the catalogue".to_string())?;
    let st = app.state.lock().await.clone();
    let src = match source.as_deref().filter(|s| !s.is_empty()) {
        Some(kind) => chosen_source(&e, kind)?,
        None => pick_source(Some(&e), &AddonFolder::default(), None)
            .ok_or_else(|| "This catalogue entry has no downloadable source".to_string())?,
    };
    let key = key_for_source(&cat, &st, &src, None);
    install_package(&app, &st, &key, &src, e.asset_hint.as_deref(), allow_non_forever.unwrap_or(false)).await
}

/// Install straight from a source the user typed or imported.
#[tauri::command]
async fn install_source(
    app: State<'_, Shared>,
    source: Source,
    key: Option<String>,
    allow_non_forever: Option<bool>,
) -> Result<Package, String> {
    let source = sources::checked_source(source)?;
    let cat = catalog_cached(&app).await;
    let st = app.state.lock().await.clone();
    let key = key_for_source(&cat, &st, &source, key.as_deref());
    install_package(&app, &st, &key, &source, None, allow_non_forever.unwrap_or(false)).await
}

#[tauri::command]
async fn install_github(
    app: State<'_, Shared>,
    repo: String,
    allow_non_forever: Option<bool>,
) -> Result<Package, String> {
    let repo = sources::parse_github_repo(&repo)
        .ok_or_else(|| "Enter a GitHub repo as owner/name or paste its URL".to_string())?;
    // If the catalogue knows this source, retain its package identity.
    let cat = catalog_cached(&app).await;
    let src = Source::Github(repo);
    let st = app.state.lock().await.clone();
    let key = key_for_source(&cat, &st, &src, None);
    install_package(&app, &st, &key, &src, None, allow_non_forever.unwrap_or(false)).await
}

fn check_recycle_ownership(st: &AppState, packages: &[Package], pkg: &Package) -> Result<(), String> {
    let protected = protected_package_folders(st, packages, &pkg.key);
    for folder in &pkg.folders {
        let Some(owner) = protected.get(&folder.to_ascii_lowercase()) else { continue };
        // Explicitly recycling a detached component is reversible. Never give
        // its separate row authority to delete the bundle's files outright.
        if !pkg.managed && questie_component(folder)
            && !pkg.folders.iter().any(|f| f.eq_ignore_ascii_case("Questie"))
            && st.record(owner).is_some_and(|rec| rec.claims("Questie"))
        {
            continue;
        }
        return Err(format!(
            "The {folder} folder belongs to another addon ({owner}), so nothing was removed"
        ));
    }
    Ok(())
}

fn forget_removed_components(st: &mut AppState, gone: &[String]) {
    // A future standalone install at the same path must not inherit this claim.
    for rec in st.records_mut() {
        if rec.claims("Questie") {
            rec.folders.retain(|f| !questie_component(f) || !gone.iter().any(|g| g.eq_ignore_ascii_case(f)));
        }
    }
}

// Read both the owners and the folders under the same lock as installation.
fn lock_for_removal(install: &str, cat: &Catalog) -> Result<(std::fs::File, AppState, Vec<Package>), String> {
    let lock = install::lock_addons(&addons_dir(install)).map_err(err)?;
    let saved = AppState::load();
    if saved.install_path.as_deref() != Some(install) {
        return Err("The selected game changed. Rescan before removing addons.".into());
    }
    let packages = build_packages(&saved, cat, &scan_with_matches(install, saved.held_questie_db()));
    Ok((lock, saved, packages))
}

// A scan can recognise a package even when its legacy records could not be
// tied to this game. Only folders claimed here may be permanently deleted.
fn owned_folders(saved: &AppState, pkg: &Package) -> Vec<String> {
    let Some(owned) = saved.installed.get(&pkg.key) else { return Vec::new() };
    pkg.folders.iter()
        .filter(|f| owned.folders.iter().any(|o| o.eq_ignore_ascii_case(f)))
        .cloned()
        .collect()
}

#[tauri::command]
async fn remove_package(
    app: State<'_, Shared>,
    key: String,
    recycle: Option<bool>,
) -> Result<Vec<String>, String> {
    remove_addon(&app, &key, |_| recycle.unwrap_or(false)).await
}

async fn remove_addon(app: &App, key: &str, may_recycle: impl FnOnce(&Package) -> bool) -> Result<Vec<String>, String> {
    let install = current_install(app).await?;
    let addons = addons_dir(&install);
    let cat = catalog_cached(app).await;
    let target = install.clone();
    let (lock, saved, pkgs) = tokio::task::spawn_blocking(move || lock_for_removal(&target, &cat))
        .await.map_err(err)??;
    let pkg = pkgs.iter().find(|p| p.key == key).ok_or("Addon not found")?;
    let to_remove = owned_folders(&saved, pkg);
    if to_remove.is_empty() {
        // Nothing of this addon was put there by us, so it is not ours to
        // delete outright: it goes to the Recycle Bin, and only when the
        // caller has asked the user that question.
        if !may_recycle(pkg) {
            return Err("That addon is not recorded as installed in this game, so nothing was removed".into());
        }
        check_recycle_ownership(&saved, &pkgs, pkg)?;
        let folders = pkg.folders.clone();
        let gone = tokio::task::spawn_blocking(move || install::recycle_folders_locked(&addons, &folders))
            .await
            .map_err(err)?
            .map_err(|e| e.to_string())?;
        let key_owned = key.to_string();
        let recycled = gone.clone();
        change_install_settings(app, &install, move |st| {
            forget_removed_components(st, &recycled);
            st.unverified.remove(&key_owned);
            st.pinned.remove(&key_owned);
            st.ignored.remove(&key_owned);
        })
        .await?;
        drop(lock);
        logi!("moved {key} to the {}: {:?}", recycle::label(), gone);
        return Ok(gone);
    }
    let gone = tokio::task::spawn_blocking(move || install::remove_folders_locked(&addons, &to_remove))
        .await
        .map_err(err)?
        .map_err(err)?;
    let key_owned = key.to_string();
    change_install_settings(app, &install, move |st| {
        st.forget_record(&key_owned);
        st.pinned.remove(&key_owned);
        st.ignored.remove(&key_owned);
    })
    .await?;
    drop(lock);
    logi!("removed {key}: {:?}", gone);
    Ok(gone)
}

#[tauri::command]
async fn open_addons_folder(app: State<'_, Shared>) -> Result<String, String> {
    let install = current_install(&app).await?;
    let dir = addons_dir(&install);
    std::fs::create_dir_all(&dir).map_err(err)?;
    tauri_plugin_opener::open_path(&dir, None::<&str>).map_err(err)?;
    Ok(dir.to_string_lossy().to_string())
}

#[tauri::command]
async fn open_log() -> Result<String, String> {
    let p = log::path();
    if !p.exists() {
        std::fs::write(&p, "").map_err(err)?;
    }
    tauri_plugin_opener::reveal_item_in_dir(&p).map_err(err)?;
    Ok(p.to_string_lossy().to_string())
}

// ---------------------------------------------------------------- import / export

#[derive(Serialize, Deserialize, Clone, Debug)]
struct ExportItem {
    name: String,
    key: String,
    #[serde(default)]
    source: Option<Source>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    folders: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
struct ExportFile {
    addonforge: u32,
    flavor: String,
    exported: u64,
    addons: Vec<ExportItem>,
}

async fn export_data(app: &App) -> Result<ExportFile, String> {
    let pkgs = scan_packages(app).await?;
    Ok(ExportFile {
        addonforge: 1,
        flavor: "forever".into(),
        exported: state::now_secs(),
        addons: pkgs
            .into_iter()
            .filter(|p| !p.ignored)
            .map(|p| ExportItem {
                name: p.name,
                key: p.key,
                source: p.source,
                version: p.installed_version,
                folders: p.folders,
            })
            .collect(),
    })
}

#[tauri::command]
async fn export_list(app: State<'_, Shared>, path: String) -> Result<usize, String> {
    let data = export_data(&app).await?;
    let n = data.addons.len();
    std::fs::write(&path, serde_json::to_vec_pretty(&data).map_err(err)?).map_err(err)?;
    logi!("exported {n} addons to {path}");
    Ok(n)
}

#[derive(Serialize, Clone)]
struct ImportRow {
    name: String,
    key: String,
    source: Option<Source>,
    installed: bool,
    installable: bool,
    why: String,
}

#[tauri::command]
async fn import_list(app: State<'_, Shared>, path: String) -> Result<Vec<ImportRow>, String> {
    let file = read_import(std::fs::File::open(&path).map_err(err)?)?;
    import_plan(&app, file).await
}

fn read_import(reader: impl std::io::Read) -> Result<ExportFile, String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    reader.take(SHARE_MAX_JSON + 1).read_to_end(&mut bytes).map_err(err)?;
    if bytes.len() as u64 > SHARE_MAX_JSON {
        return Err("That addon list is too big (maximum 512 KB)".into());
    }
    let file: ExportFile = serde_json::from_slice(&bytes).map_err(|e| format!("not an AddonForge list: {e}"))?;
    if file.addons.len() > SHARE_MAX_ADDONS {
        return Err("That addon list contains too many addons (maximum 500)".into());
    }
    Ok(file)
}

/// What an imported list would do: which addons are already here, which can be
/// installed and why the rest can't. Untrusted input: every source is checked.
async fn import_plan(app: &App, file: ExportFile) -> Result<Vec<ImportRow>, String> {
    let have: Vec<String> = scan_packages(app).await?.into_iter().map(|p| p.key).collect();
    let cat = catalog_cached(app).await;
    let st = app.state.lock().await.clone();
    Ok(file
        .addons
        .into_iter()
        .map(|it| {
            let key = it.source.as_ref().map(|src| key_for_source(&cat, &st, src, Some(&it.key)))
                .unwrap_or(it.key);
            let installed = have.contains(&key);
            let checked = it.source.clone().map(|s| sources::checked_source(s)
                .and_then(|src| check_catalog_download(&cat, &src)));
            let (installable, why) = match checked {
                None => (false, "no download source in this list".into()),
                Some(Err(why)) => (false, why),
                Some(Ok(_)) => (true, String::new()),
            };
            ImportRow { name: it.name, key, source: it.source, installed, installable, why }
        })
        .collect())
}

// ---------------------------------------------------------------- share codes
//
// The addon list as one line of text people can paste into Discord: "AF1:"
// + base64url(deflate(JSON)). Names, keys and sources only (no versions,
// folders or settings). Nothing goes to a server; pasting a code shows the
// same plan as importing a file, and nothing installs until the user says so.

const SHARE_PREFIX: &str = "AF1:";
/// The website page that shows a share code to people without the app. The
/// code goes after the #, so the page decodes it and no server ever sees it.
const SHARE_PAGE: &str = "https://topher121.github.io/AddonForge/share.html#";
const SHARE_MAX_CHARS: usize = 64 * 1024;
const SHARE_MAX_JSON: u64 = 512 * 1024;
const SHARE_MAX_ADDONS: usize = 500;

fn encode_share(file: &ExportFile) -> Result<String, String> {
    use base64::Engine;
    use std::io::Write;
    let json = serde_json::to_vec(file).map_err(err)?;
    let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    z.write_all(&json).map_err(err)?;
    let packed = z.finish().map_err(err)?;
    Ok(format!("{SHARE_PREFIX}{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(packed)))
}

fn decode_share(code: &str) -> Result<ExportFile, String> {
    use base64::Engine;
    use std::io::Read;
    const BAD: &str = "That isn't an AddonForge share code (they start with AF1:)";
    let code: String = code.trim().trim_matches('`').chars().filter(|c| !c.is_whitespace()).collect();
    // A pasted share link: the code is everything after the last #, and some
    // chat apps escape its colon.
    let code = code.rsplit('#').next().unwrap_or_default().to_string();
    let code = match code.get(..6) {
        Some(p) if p.eq_ignore_ascii_case("AF1%3A") => format!("{SHARE_PREFIX}{}", &code[6..]),
        _ => code,
    };
    if code.len() > SHARE_MAX_CHARS {
        return Err("That share code is too long".into());
    }
    let body = code
        .get(..SHARE_PREFIX.len())
        .filter(|p| p.eq_ignore_ascii_case(SHARE_PREFIX))
        .map(|_| &code[SHARE_PREFIX.len()..])
        .ok_or(BAD)?;
    let packed = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(body.trim_end_matches('=')).map_err(|_| BAD)?;
    let mut json = Vec::new();
    flate2::read::DeflateDecoder::new(&packed[..])
        .take(SHARE_MAX_JSON + 1)
        .read_to_end(&mut json)
        .map_err(|_| "That share code is damaged (was it copied in full?)")?;
    if json.len() as u64 > SHARE_MAX_JSON {
        return Err("That share code is too big".into());
    }
    let file: ExportFile = serde_json::from_slice(&json).map_err(|_| "That share code is damaged (was it copied in full?)")?;
    if file.addons.len() > SHARE_MAX_ADDONS {
        return Err("That share code lists too many addons".into());
    }
    Ok(file)
}

#[derive(Serialize)]
struct ShareCode {
    code: String,
    link: String,
    count: usize,
}

#[tauri::command]
async fn share_code(app: State<'_, Shared>) -> Result<ShareCode, String> {
    let mut data = export_data(&app).await?;
    for a in &mut data.addons {
        a.version = None;
        a.folders.clear();
    }
    let count = data.addons.len();
    let code = encode_share(&data)?;
    Ok(ShareCode { link: format!("{SHARE_PAGE}{code}"), code, count })
}

#[tauri::command]
async fn import_code(app: State<'_, Shared>, code: String) -> Result<Vec<ImportRow>, String> {
    import_plan(&app, decode_share(&code)?).await
}

// ---------------------------------------------------------------- self-update

#[tauri::command]
async fn check_self_update(app: State<'_, Shared>) -> Result<selfupdate::SelfUpdate, String> {
    let url = std::env::var("ADDONFORGE_UPDATE_URL").ok();
    let mut r = selfupdate::check(&app.client, url.as_deref()).await;
    let st = app.state.lock().await;
    if st.skip_self_update.as_deref() == Some(r.tag.as_str()) {
        r.available = false;
    }
    if let Some(e) = &r.error {
        logi!("self-update check: {e}");
    } else {
        logi!("self-update check: latest {} (available: {})", r.tag, r.available);
    }
    Ok(r)
}

#[tauri::command]
async fn skip_self_update(app: State<'_, Shared>, tag: String) -> Result<(), String> {
    change_settings(&app, |st| st.skip_self_update = Some(tag)).await
}

#[cfg(windows)]
#[tauri::command]
async fn apply_self_update(app: State<'_, Shared>, handle: tauri::AppHandle) -> Result<String, String> {
    let url = std::env::var("ADDONFORGE_UPDATE_URL").ok();
    let r = selfupdate::check(&app.client, url.as_deref()).await;
    let latest = r.latest.ok_or_else(|| r.error.unwrap_or_else(|| "no update info".into()))?;
    if !r.available {
        return Err("Already up to date".into());
    }
    let new_exe = selfupdate::apply(&app.client, &latest).await.map_err(|e| {
        loge!("self-update: {e}");
        e.to_string()
    })?;
    let h = handle.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(600)).await;
        h.exit(0);
    });
    Ok(new_exe.to_string_lossy().to_string())
}

/// Not Windows: releases only carry a Windows exe, so open the releases
/// page instead and keep running. "browser" tells the UI which happened.
#[cfg(not(windows))]
#[tauri::command]
async fn apply_self_update() -> Result<String, String> {
    tauri_plugin_opener::open_url(selfupdate::RELEASES_URL, None::<&str>).map_err(err)?;
    Ok("browser".into())
}

/// First launch of a newer build: return that build's release notes once.
/// Never on a fresh install (nothing to compare with), never for dev builds.
#[derive(Serialize)]
struct WhatsNew {
    version: String,
    build: u32,
    notes: String,
}

/// Every build's note between the one last seen and the one running, oldest
/// first, each headed by its build number when there is more than one.
/// Falls back to the single current note (older manifests have no history).
fn whats_new_text(l: &selfupdate::Latest, last_seen: u32, current: u32) -> String {
    let mut entries: Vec<&selfupdate::HistoryNote> = l
        .history
        .iter()
        .filter(|h| h.build <= current && (last_seen == 0 || h.build > last_seen) && !h.notes.trim().is_empty())
        .collect();
    entries.sort_by_key(|h| h.build);
    entries.dedup_by_key(|h| h.build);
    if last_seen == 0 {
        entries.retain(|h| h.build == current);
    }
    if entries.is_empty() {
        return l.notes.clone();
    }
    if entries.len() == 1 {
        return entries[0].notes.clone();
    }
    entries
        .iter()
        .map(|h| format!("Build {}{}\n{}", h.build, if h.version.is_empty() { String::new() } else { format!(" (v{})", h.version) }, h.notes.trim()))
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[tauri::command]
async fn whats_new(app: State<'_, Shared>) -> Result<Option<WhatsNew>, String> {
    let current = selfupdate::build();
    if current == 0 {
        return Ok(None);
    }
    let (last, has_history) = {
        let st = app.state.lock().await;
        let has_records = st.records().next().is_some();
        (st.last_seen_build, has_records)
    };
    if last == current {
        return Ok(None);
    }
    // Existing user if: we recorded a previous build, or the self-updater
    // launched us, or they already have addons managed by AddonForge
    // (people on builds before this field existed). Otherwise fresh install.
    let just_updated = std::env::var("ADDONFORGE_JUST_UPDATED").is_ok();
    let existing = last != 0 || just_updated || has_history;
    let mut result = None;
    if existing {
        let url = std::env::var("ADDONFORGE_UPDATE_URL").ok();
        let r = selfupdate::check(&app.client, url.as_deref()).await;
        if let Some(l) = r.latest {
            if l.build == current {
                let notes = whats_new_text(&l, last, current);
                if !notes.trim().is_empty() {
                    result = Some(WhatsNew { version: l.version, build: l.build, notes });
                }
            }
        }
    }
    change_settings(&app, |st| st.last_seen_build = current).await?;
    Ok(result)
}

// ---------------------------------------------------------------- diagnostics

#[tauri::command]
async fn diagnostics(app: State<'_, Shared>) -> Result<String, String> {
    let st = app.state.lock().await.clone();
    let install = st.install_path.as_deref().and_then(|p| wow::describe_install(Path::new(p)));
    let pkgs = scan_packages(&app).await.unwrap_or_default();
    let mut s = String::new();
    s.push_str(&format!("AddonForge v{} build {}\n", selfupdate::version(), selfupdate::build()));
    s.push_str(&format!("OS: {} {}\n", std::env::consts::OS, std::env::consts::ARCH));
    s.push_str(&format!("Exe: {}\n", std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default()));
    match &install {
        Some(i) => s.push_str(&format!("Install: {} ({}, {})\n", i.path, i.product, i.label)),
        None => s.push_str("Install: none selected\n"),
    }
    s.push_str(&format!(
        "CurseForge: {} | pre-releases: {} | pinned: {} | ignored: {}\n",
        if sources::curseforge::available() { "yes" } else { "no" },
        st.allow_prerelease,
        st.pinned.len(),
        st.ignored.len()
    ));
    s.push_str(&format!("Addons on disk: {}\n", pkgs.len()));
    for p in &pkgs {
        s.push_str(&format!(
            "  - {} [{}] {} {}{}\n",
            p.name,
            p.status,
            p.installed_version.clone().unwrap_or_default(),
            p.source_label,
            if p.managed { " (managed)" } else { "" }
        ));
    }
    s.push_str("\n--- log tail ---\n");
    s.push_str(&log::tail(40));
    Ok(redact_paths(&s))
}

/// Replace the user's home folder (and any `C:\Users\<name>` path) with a
/// placeholder, so a report can be shared without showing a Windows username.
fn redact_paths(text: &str) -> String {
    let mut out = text.to_string();
    if let Some(home) = dirs::home_dir() {
        let home = home.to_string_lossy().to_string();
        if !home.is_empty() {
            out = out.replace(&home, "~");
            out = out.replace(&home.replace('\\', "/"), "~");
        }
    }
    // Any remaining users folder, from either slash style.
    for marker in ["Users\\", "Users/"] {
        let mut result = String::new();
        let mut rest = out.as_str();
        while let Some(i) = rest.find(marker) {
            result.push_str(&rest[..i + marker.len()]);
            rest = &rest[i + marker.len()..];
            let name_end = rest.find(|c: char| c == '\\' || c == '/' || c.is_whitespace()).unwrap_or(rest.len());
            result.push_str("<user>");
            rest = &rest[name_end..];
        }
        result.push_str(rest);
        out = result;
    }
    out
}

// ---------------------------------------------------------------- boot

fn make_app() -> Shared {
    let redirects = reqwest::redirect::Policy::custom(|attempt| {
        let from = attempt.previous().last().and_then(|u| u.host_str().map(str::to_owned));
        if attempt.previous().len() >= 10 {
            attempt.error("too many redirects")
        } else if !sources::curseforge::redirect_keeps_key_home(from.as_deref(), attempt.url().host_str()) {
            attempt.error("CurseForge redirected away from its API host")
        } else {
            attempt.follow()
        }
    });
    let client = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        // Applies to every hop, so a redirect can't downgrade a download to plain http.
        .https_only(true)
        .redirect(redirects)
        .timeout(std::time::Duration::from_secs(120))
        .connect_timeout(std::time::Duration::from_secs(15))
        .build()
        .expect("http client");
    let st = AppState::load();
    if let Some(p) = &st.install_path {
        install::clean_tmp(&addons_dir(p));
    }
    Arc::new(App {
        client,
        state: Mutex::new(st),
        catalog: Mutex::new(None),
        stats: Mutex::new(None),
        icon_cache: Mutex::new(HashMap::new()),
    })
}

/// Headless mode: prints JSON, returns a process exit code.
pub fn cli(args: &[String]) -> i32 {
    let rt = tokio::runtime::Runtime::new().expect("tokio");
    let app = make_app();
    let out = |v: serde_json::Value| println!("{}", serde_json::to_string_pretty(&v).unwrap());
    let cmd = args.first().map(String::as_str).unwrap_or("help");
    let res: Result<serde_json::Value, String> = rt.block_on(async {
        match cmd {
            "installs" => {
                let found = wow::find_installs();
                if app.state.lock().await.install_path.is_none() {
                    if let Some(f) = found.iter().find(|i| i.flavor == "forever") {
                        let path = f.path.clone();
                        change_settings(&app, |st| {
                            if st.install_path.is_none() {
                                st.select_install(path.clone());
                            }
                        })
                        .await?;
                    }
                }
                let selected = app.state.lock().await.install_path.clone();
                Ok(serde_json::json!({ "installs": found, "selected": selected }))
            }
            "use" => {
                let p = args.get(1).ok_or("usage: use <product folder>")?;
                let info = wow::describe_install(&std::path::absolute(p).map_err(err)?).ok_or("not a WoW product folder")?;
                let path = info.path.clone();
                change_settings(&app, |st| st.select_install(path)).await?;
                Ok(serde_json::to_value(info).unwrap())
            }
            "scan" => Ok(serde_json::to_value(scan_packages(&app).await?).unwrap()),
            "check" => {
                refresh_fingerprints(&app).await;
                let mut pkgs = scan_packages(&app).await?;
                remember_curse_holds(&app, &pkgs).await;
                let cat = catalog_cached(&app).await;
                check_all(app.clone(), &mut pkgs, &cat).await;
                Ok(serde_json::to_value(pkgs).unwrap())
            }
            "fingerprints" => {
                // Diagnostics: every folder's CurseForge fingerprint and match.
                let install = current_install(&app).await?;
                let dir = addons_dir(&install);
                let root = PathBuf::from(&install);
                let all = tokio::task::spawn_blocking(move || {
                    wow::scan_addons(&root).into_iter()
                        .filter_map(|f| fingerprint::folder_fingerprint(&dir.join(&f.folder)).map(|fp| (f.folder, fp)))
                        .collect::<Vec<_>>()
                }).await.map_err(err)?;
                let n = sources::curseforge::match_fingerprints(&app.client, &install, &all, &[]).await.map_err(err)?;
                let rows: Vec<_> = all.iter().map(|(f, fp)| {
                    let m = sources::curseforge::folder_match(&install, f);
                    serde_json::json!({ "folder": f, "fingerprint": fp,
                        "mod_id": m.as_ref().map(|m| m.mod_id), "file": m.map(|m| m.file_name) })
                }).collect();
                Ok(serde_json::json!({ "matched": n, "folders": rows }))
            }
            "catalog" => {
                let cat = catalog_cached(&app).await;
                Ok(serde_json::to_value(cat).unwrap())
            }
            "resolve" => {
                let cat = catalog_cached(&app).await;
                let st = app.state.lock().await.clone();
                let want: Vec<&CatalogEntry> = if args.get(1).map(String::as_str) == Some("all") {
                    cat.addons.iter().collect()
                } else {
                    cat.addons.iter().filter(|e| args[1..].iter().any(|a| a == &e.id)).collect()
                };
                let sem = Arc::new(Semaphore::new(8));
                let mut set = tokio::task::JoinSet::new();
                for e in want {
                    let e = e.clone();
                    let app = app.clone();
                    let sem = sem.clone();
                    let st = st.clone();
                    set.spawn(async move {
                        let _p = sem.acquire().await;
                        let src = pick_source(Some(&e), &AddonFolder::default(), None);
                        let r = match &src {
                            Some(s) => sources::resolve(
                                &app.client,
                                s,
                                ResolveOpts {
                                    asset_hint: e.asset_hint.as_deref(),
                                    wago_key: None,
                                    prerelease: st.allow_prerelease,
                                },
                            )
                            .await
                            .map_err(|x| x.to_string()),
                            None => Err("link-only".into()),
                        };
                        serde_json::json!({
                            "id": e.id,
                            "source": src.map(|s| s.label()),
                            "ok": r.is_ok(),
                            "version": r.as_ref().ok().map(|r| r.version.clone()),
                            "forever": r.as_ref().ok().and_then(|r| r.forever),
                            "prerelease": r.as_ref().ok().map(|r| r.prerelease),
                            "file": r.as_ref().ok().map(|r| r.filename.clone()),
                            "error": r.err(),
                        })
                    });
                }
                let mut rows = Vec::new();
                while let Some(Ok(v)) = set.join_next().await {
                    rows.push(v);
                }
                rows.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
                Ok(serde_json::Value::Array(rows))
            }
            "update" => {
                let key = args.get(1).ok_or("usage: update <package key>")?;
                let st = app.state.lock().await.clone();
                let pkgs = scan_game(&app, &st).await?;
                let pkg = pkgs.into_iter().find(|p| &p.key == key).ok_or("no such package")?;
                let src = pkg.source.clone().ok_or("package has no source")?;
                let cat = catalog_cached(&app).await;
                let (hint, _) = entry_hint(&cat, &pkg);
                let force = args.iter().any(|a| a == "--force");
                if let Some(b) = auto_backup(&app).await {
                    logi!("automatic WTF backup: {b}");
                }
                let rec = install_from(&app, &st, key, &src, hint.as_deref(), force).await?;
                Ok(serde_json::to_value(rec).unwrap())
            }
            "share" => {
                let mut data = export_data(&app).await?;
                for a in &mut data.addons {
                    a.version = None;
                    a.folders.clear();
                }
                let code = encode_share(&data)?;
                Ok(serde_json::json!({ "count": data.addons.len(), "link": format!("{SHARE_PAGE}{code}"), "code": code }))
            }
            "share-open" => {
                let code = args.get(1).ok_or("usage: share-open <code>")?;
                let plan = import_plan(&app, decode_share(code)?).await?;
                Ok(serde_json::to_value(plan.into_iter().map(|r| serde_json::json!({
                    "name": r.name, "installed": r.installed, "installable": r.installable, "why": r.why,
                })).collect::<Vec<_>>()).unwrap())
            }
            "install" => {
                let id = args.get(1).ok_or("usage: install <catalog id>")?;
                let cat = catalog_cached(&app).await;
                let e = cat.addons.iter().find(|e| &e.id == id).cloned().ok_or("not in catalogue")?;
                let st = app.state.lock().await.clone();
                let src = pick_source(Some(&e), &AddonFolder::default(), None).ok_or("no source")?;
                let force = args.iter().any(|a| a == "--force");
                let key = key_for_source(&cat, &st, &src, None);
                let rec = install_from(&app, &st, &key, &src, e.asset_hint.as_deref(), force).await?;
                Ok(serde_json::to_value(rec).unwrap())
            }
            "backup" => Ok(serde_json::to_value(do_backup(&app).await?).unwrap()),
            "search" => {
                let q = args[1..].join(" ");
                let mods = sources::curseforge::search(&app.client, &q, 15).await.map_err(|e| e.to_string())?;
                let st = app.state.lock().await.clone();
                Ok(serde_json::Value::Array(mods.iter().map(|m| serde_json::json!({
                    "id": m.id, "name": m.name, "downloads": m.download_count,
                    "distribution": m.allow_mod_distribution,
                    "pick": format!("{:?}", sources::curseforge::pick_file(m, st.allow_prerelease)),
                    "get": sources::curseforge::get_link(m, st.allow_prerelease),
                })).collect()))
            }
            "changelog" => {
                // Dry look at what the details window shows for a CurseForge project.
                let id: u64 = args.get(1).and_then(|s| s.parse().ok()).ok_or("usage: changelog <curseforge project id>")?;
                let prerelease = app.state.lock().await.allow_prerelease;
                let c = sources::curseforge::changelog(&app.client, id, prerelease).await.map_err(err)?;
                let d = c.map(curse_details).unwrap_or_default();
                Ok(serde_json::json!({ "summary": d.summary, "version": d.changelog_version, "changelog": d.changelog }))
            }
            "curse" => {
                let id: u64 = args.get(1).and_then(|s| s.parse().ok()).ok_or("usage: curse <project id> [--force]")?;
                let force = args.iter().any(|a| a == "--force");
                let src = Source::Curse(id);
                let cat = catalog_cached(&app).await;
                let st = app.state.lock().await.clone();
                let key = key_for_source(&cat, &st, &src, None);
                let rec = install_from(&app, &st, &key, &src, None, force).await?;
                Ok(serde_json::to_value(rec).unwrap())
            }
            "github" => {
                let repo = args.get(1).and_then(|r| sources::parse_github_repo(r)).ok_or("usage: github <owner/repo>")?;
                let force = args.iter().any(|a| a == "--force");
                let src = Source::Github(repo);
                let cat = catalog_cached(&app).await;
                let st = app.state.lock().await.clone();
                let key = key_for_source(&cat, &st, &src, None);
                let rec = install_from(&app, &st, &key, &src, None, force).await?;
                Ok(serde_json::to_value(rec).unwrap())
            }
            "remove" => {
                let key = args.get(1).ok_or("usage: remove <package key>")?;
                // Addons an older build recorded could always be removed here. Those
                // whose files can't be checked go to the Recycle Bin instead.
                let gone = remove_addon(&app, key, |p| p.recorded).await?;
                Ok(serde_json::json!({ "removed": gone }))
            }
            "prerelease" => {
                let v = args.get(1).map(|s| s == "on").unwrap_or(false);
                change_settings(&app, |st| st.allow_prerelease = v).await?;
                Ok(serde_json::json!({ "allow_prerelease": v }))
            }
            "pin" | "ignore" => {
                let key = args.get(1).ok_or("usage: pin|ignore <key> on|off")?.clone();
                let on = args.get(2).map(|s| s == "on").unwrap_or(true);
                change_settings(&app, |st| {
                    let set = if cmd == "pin" { &mut st.pinned } else { &mut st.ignored };
                    if on { set.insert(key.clone()); } else { set.remove(&key); }
                })
                .await?;
                Ok(serde_json::json!({ cmd: key, "on": on }))
            }
            "export" => {
                let path = args.get(1).ok_or("usage: export <file.json>")?;
                let data = export_data(&app).await?;
                std::fs::write(path, serde_json::to_vec_pretty(&data).map_err(err)?).map_err(err)?;
                Ok(serde_json::json!({ "exported": data.addons.len(), "path": path }))
            }
            "selfcheck" => {
                let url = args.get(1).cloned().or_else(|| std::env::var("ADDONFORGE_UPDATE_URL").ok());
                let r = selfupdate::check(&app.client, url.as_deref()).await;
                Ok(serde_json::to_value(r).unwrap())
            }
            #[cfg(not(windows))]
            "selfupdate" => Err(format!("self-update is Windows-only; get the new version from {}", selfupdate::RELEASES_URL)),
            #[cfg(windows)]
            "selfupdate" => {
                let url = args.get(1).cloned().or_else(|| std::env::var("ADDONFORGE_UPDATE_URL").ok());
                let r = selfupdate::check(&app.client, url.as_deref()).await;
                let latest = r.latest.ok_or("no update info")?;
                let force = args.iter().any(|a| a == "--force");
                if !r.available && !force {
                    return Err("already up to date (use --force to test)".into());
                }
                let p = selfupdate::apply(&app.client, &latest).await.map_err(err)?;
                Ok(serde_json::json!({ "started": p }))
            }
            "diag" => {
                let st = app.state.lock().await.clone();
                Ok(serde_json::json!({ "state": st, "log_tail": log::tail(20) }))
            }
            _ => Err("usage: addonforge --cli installs | use <dir> | scan | check | catalog | resolve <id..>|all | update <key> [--force] | install <catalog-id> [--force] | github <owner/repo> [--force] | prerelease on|off | pin|ignore <key> on|off | export <file> | selfcheck [url] | selfupdate [url] [--force] | diag".into()),
        }
    });
    match res {
        Ok(v) => {
            out(v);
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

pub fn run() {
    logi!("AddonForge v{} build {} starting", selfupdate::version(), selfupdate::build());
    let app = make_app();

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(app)
        .invoke_handler(tauri::generate_handler![
            get_settings,
            find_installs,
            live_folder_hint,
            dismiss_live_hint,
            backup_wtf,
            open_backups_folder,
            set_install_path,
            set_prefs,
            set_pin,
            set_ignore,
            scan,
            check_updates,
            update_package,
            catalog_list,
            catalog_curse_downloads,
            catalog_curse_links,
            bundles,
            curse_search,
            install_curse,
            package_icons,
            catalog_icons,
            addon_details,
            install_catalog,
            install_source,
            install_github,
            remove_package,
            open_addons_folder,
            open_log,
            export_list,
            share_code,
            import_code,
            import_list,
            preview_zip,
            install_zip,
            check_self_update,
            skip_self_update,
            apply_self_update,
            whats_new,
            diagnostics,
            app_ready,
        ])
        .run(tauri::generate_context!())
        .expect("error while running AddonForge");
}

/// Called by the interface once it has finished starting. A copy that was just
/// updated counts as started only from this point, so a window that loads but
/// cannot run keeps the previous copy as a fallback.
#[tauri::command]
fn app_ready() {
    selfupdate::confirm_started();
}

pub fn note_replace(old: std::path::PathBuf, marker: Option<std::path::PathBuf>) {
    selfupdate::note_replace(old, marker);
}

#[cfg(test)]
mod tests {
    use sources::curseforge::FolderMatch;

    fn share_item(name: &str, source: Option<Source>) -> ExportItem {
        ExportItem { name: name.into(), key: format!("k:{name}"), source, version: None, folders: vec![] }
    }

    #[test]
    fn share_codes_round_trip_and_stay_short() {
        let addons: Vec<ExportItem> = (0..25)
            .map(|i| share_item(&format!("Addon number {i}"), Some(Source::Github(format!("SomeAuthor/addon-{i}")))))
            .chain([share_item("Details", Some(Source::Curse(61284))), share_item("Mine", None)])
            .collect();
        let file = ExportFile { addonforge: 1, flavor: "forever".into(), exported: 0, addons };
        let code = encode_share(&file).unwrap();
        assert!(code.starts_with("AF1:"));
        assert!(code.len() < 2000, "fits in one Discord message: {}", code.len());
        // Pasted with stray spaces, line breaks and Discord code backticks.
        let messy = format!("`  {}\n{} `", &code[..40], &code[40..]);
        let back = decode_share(&messy).unwrap();
        assert_eq!(back.addons.len(), 27);
        assert_eq!(back.addons[25].source, Some(Source::Curse(61284)));
        assert_eq!(back.addons[26].source, None);
        // The website link works too, with the colon escaped or not.
        assert_eq!(decode_share(&format!("{SHARE_PAGE}{code}")).unwrap().addons.len(), 27);
        let escaped = format!("{SHARE_PAGE}AF1%3a{}", &code[4..]);
        assert_eq!(decode_share(&escaped).unwrap().addons.len(), 27);
        assert!(decode_share("https://example.com/#nothing").is_err());
    }

    #[test]
    fn bad_share_codes_are_refused() {
        assert!(decode_share("hello").is_err());
        assert!(decode_share("AF1:not base64 at all!!").is_err());
        assert!(decode_share("AF1:AAAA").is_err());
        assert!(decode_share(&format!("AF1:{}", "A".repeat(70_000))).is_err());
        // A tiny code that inflates past the limit (a "zip bomb") is refused.
        use base64::Engine;
        use std::io::Write;
        let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        z.write_all(&vec![b' '; 2 * 1024 * 1024]).unwrap();
        let bomb = format!("AF1:{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(z.finish().unwrap()));
        assert!(bomb.len() < SHARE_MAX_CHARS);
        assert_eq!(decode_share(&bomb).unwrap_err(), "That share code is too big");
    }

    #[test]
    fn only_the_oldest_automatic_backups_are_pruned() {
        let dir = std::env::temp_dir().join(format!("af-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let t0 = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        for i in 0..7 {
            let f = dir.join(format!("WTF-forever-auto-2026112{i}-1200.zip"));
            std::fs::write(&f, "x").unwrap();
            std::fs::File::options().write(true).open(&f).unwrap()
                .set_modified(t0 + std::time::Duration::from_secs(i * 60)).unwrap();
        }
        std::fs::write(dir.join("WTF-forever-20261120-1200.zip"), "manual").unwrap();
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        prune_auto_backups(&dir, 5);
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left.len(), 7);
        assert!(left.contains(&"WTF-forever-20261120-1200.zip".to_string()));
        assert!(!left.contains(&"WTF-forever-auto-20261120-1200.zip".to_string()));
        assert!(!left.contains(&"WTF-forever-auto-20261121-1200.zip".to_string()));
        assert!(left.contains(&"WTF-forever-auto-20261126-1200.zip".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_curseforge_questiedb_is_its_own_package_and_questie_follows_it() {
        let cat = Catalog {
            addons: vec![CatalogEntry {
                id: "questie".into(), name: "Questie".into(), github: Some("Questie/Questie".into()),
                curse: Some(334372), folders: vec!["Questie".into(), "QuestieDB".into()],
                group_required_dependencies: true, ..Default::default()
            }],
            ..Default::default()
        };
        let questie = AddonFolder { folder: "Questie".into(), title: "Questie".into(), version: Some("12.7.0".into()),
            dependencies: vec!["QuestieDB".into()], ..Default::default() };
        let db = |curse| AddonFolder { folder: "QuestieDB".into(), title: "QuestieDB".into(), version: Some("1.0.14".into()), curse, ..Default::default() };
        // GitHub bundle (no CurseForge match for the database): one package, as before.
        let pkgs = build_packages(&AppState::default(), &cat, &[questie.clone(), db(None)]);
        assert_eq!(pkgs.len(), 1);
        assert_eq!(pkgs[0].source, Some(Source::Github("Questie/Questie".into())));
        // From the CurseForge app: two packages.
        let pkgs = build_packages(&AppState::default(), &cat, &[questie.clone(), db(Some(555))]);
        assert_eq!(pkgs.len(), 2);
        let q = pkgs.iter().find(|p| p.key == "cat:questie").unwrap();
        let d = pkgs.iter().find(|p| p.key == "curse:555").unwrap();
        assert_eq!(q.folders, vec!["Questie".to_string()]);
        assert_eq!(d.folders, vec!["QuestieDB".to_string()]);
        if sources::curseforge::available() {
            assert_eq!(q.source, Some(Source::Curse(334372)));
            assert_eq!(d.source, Some(Source::Curse(555)));
        }
        // Installed by us as the bundle: stays one package whatever the id says.
        let mut st = AppState::default();
        st.installed.insert("cat:questie".into(), Installed {
            source: "github".into(), source_id: "Questie/Questie".into(), version: "x".into(),
            folders: vec!["Questie".into(), "QuestieDB".into()], ..Default::default()
        });
        assert_eq!(build_packages(&st, &cat, &[questie, db(Some(555))]).len(), 1);
    }

    #[test]
    fn fingerprint_match_gives_an_unknown_folder_its_curseforge_source() {
        // Issue #8: a CurseForge-app install with no TOC ids and no catalogue entry.
        let mut folders = vec![
            AddonFolder { folder: "NodeSight".into(), title: "Node Sight".into(), version: Some("2.0.4".into()), ..Default::default() },
            AddonFolder { folder: "NodeSight_Data".into(), title: "Node Sight Data".into(), dependencies: vec!["NodeSight".into()], ..Default::default() },
            // Wago-only TOC (Wago is no longer a source): CurseForge takes over.
            AddonFolder { folder: "AHledger".into(), title: "AHledger".into(), wago: Some("abc".into()), ..Default::default() },
            // A folder with its own id keeps it.
            AddonFolder { folder: "Tagged".into(), title: "Tagged".into(), curse: Some(7), ..Default::default() },
            AddonFolder { folder: "Mine".into(), title: "Mine".into(), ..Default::default() },
        ];
        let hit = |mod_id| Some(FolderMatch { mod_id, file_name: "x".into() });
        apply_matches(&mut folders, |f| match f {
            "NodeSight" | "NodeSight_Data" => hit(100),
            "AHledger" => hit(200),
            "Tagged" => hit(999),
            _ => None,
        });
        assert_eq!(folders[3].curse, Some(7));
        assert_eq!(folders[4].curse, None);
        let pkgs = build_packages(&AppState::default(), &Catalog::default(), &folders);
        let node = pkgs.iter().find(|p| p.folders.iter().any(|f| f == "NodeSight")).unwrap();
        assert_eq!(node.folders.len(), 2, "both modules of one project form one package");
        let ah = pkgs.iter().find(|p| p.name == "AHledger").unwrap();
        let mine = pkgs.iter().find(|p| p.name == "Mine").unwrap();
        if sources::curseforge::available() {
            assert_eq!(node.source, Some(Source::Curse(100)));
            assert_eq!(ah.source, Some(Source::Curse(200)));
        }
        assert_eq!(mine.source, None);
    }

    #[test]
    fn live_folder_beats_beta_folder() {
        // Forward slashes: a separator on every platform CI runs on.
        let mk = |p: &str| WowInstall { path: p.into(), product: "x".into(), flavor: "forever".into(), label: "WoW: Forever".into() };
        let both = vec![mk("wow/_classic_beta_"), mk("wow/_forever_")];
        assert_eq!(preferred_forever(&both).unwrap().path, "wow/_forever_");
        let beta_only = vec![mk("wow/_classic_beta_")];
        assert_eq!(preferred_forever(&beta_only).unwrap().path, "wow/_classic_beta_");
        assert!(preferred_forever(&[]).is_none());
        assert_eq!(folder_name("wow/_Forever_"), "_forever_");
    }

    #[test]
    fn whats_new_joins_skipped_builds() {
        use selfupdate::{HistoryNote, Latest};
        let h = |b: u32, n: &str| HistoryNote { version: "0.4.0".into(), build: b, notes: n.into() };
        let l = Latest { version: "0.4.0".into(), build: 22, notes: "twenty-two".into(), history: vec![h(22, "twenty-two"), h(21, "twenty-one"), h(20, "twenty"), h(19, "nineteen")], ..Default::default() };
        let t = whats_new_text(&l, 19, 22);
        assert!(t.starts_with("Build 20 (v0.4.0)\ntwenty"), "{t}");
        assert!(t.contains("Build 21") && t.ends_with("twenty-two"));
        assert!(!t.contains("nineteen"));
        assert_eq!(whats_new_text(&l, 21, 22), "twenty-two");
        assert_eq!(whats_new_text(&l, 0, 22), "twenty-two", "no record of a previous build: just this one");
        let bare = Latest { build: 22, notes: "only".into(), ..Default::default() };
        assert_eq!(whats_new_text(&bare, 19, 22), "only");
    }

    #[test]
    fn stamp_is_sortable_and_sane() {
        let s = chrono_stamp();
        assert_eq!(s.len(), 13, "{s}");
        assert!(s.starts_with("20"), "{s}");
        assert_eq!(&s[8..9], "-");
    }

    #[test]
    fn a_curseforge_release_name_is_only_an_update_when_it_plainly_is() {
        assert_eq!(version_numbers("Bartender4-4.16.0"), Some(vec![4, 16, 0]), "the 4 in the name is not a version");
        assert_eq!(version_numbers("Details!-v12.1.2"), Some(vec![12, 1, 2]));
        assert_eq!(version_numbers("Leatrix_Plus_Forever_1.60.01.zip"), Some(vec![1, 60, 1]));
        assert_eq!(version_numbers("12.1.2 (release)"), Some(vec![12, 1, 2]));
        assert_eq!(version_numbers("HealBot"), None);

        assert!(later_version("4.15.3", "Bartender4-4.16.0"));
        assert!(later_version("1.2", "1.2.1"));
        assert!(!later_version("4.16.0", "Bartender4-4.16.0"), "same version");
        assert!(!later_version("4.16.1", "Bartender4-4.16.0"), "older on CurseForge");
        assert!(!later_version("1.2.0", "1.2"), "a shorter name is not an update");
        // Nothing readable as a version never claims an update.
        assert!(!later_version("latest", "Bartender4-4.16.0"));
        assert!(!later_version("4.15.3", "nightly build"));
    }

    #[test]
    fn chosen_source_respects_what_the_entry_offers() {
        let mut e = CatalogEntry::default();
        e.name = "Thing".into();
        e.github = Some("a/b".into());
        e.curse = Some(5);
        e.wago = Some("w".into());
        assert!(matches!(chosen_source(&e, "github"), Ok(Source::Github(r)) if r == "a/b"));
        assert!(chosen_source(&e, "wago").is_err(), "Wago is not a source any more");
        assert!(chosen_source(&e, "wowi").is_err(), "not listed");
        assert!(chosen_source(&e, "bogus").is_err());
        e.curse_locked = true;
        assert!(chosen_source(&e, "curse").is_err(), "opted-out authors stay link only");
    }

    use super::*;

    fn folder(name: &str, deps: &[&str], part_of: Option<&str>) -> AddonFolder {
        AddonFolder {
            folder: name.into(),
            title: name.into(),
            version: Some("1.0".into()),
            dependencies: deps.iter().map(|s| s.to_string()).collect(),
            part_of: part_of.map(|s| s.to_string()),
            interfaces: vec![16001],
            forever_interface: true,
            ..Default::default()
        }
    }

    #[test]
    fn installed_retail_addons_are_flagged_on_forever_but_classic_era_ones_are_not() {
        let with = |name: &str, nums: &[u32]| AddonFolder {
            interfaces: nums.to_vec(),
            forever_interface: nums.iter().any(|n| wow::FOREVER_INTERFACE_RANGE.contains(n)),
            ..folder(name, &[], None)
        };
        let folders = vec![
            with("Leatrix_Plus", &[120007]),
            with("OldClassic", &[11507]),
            with("Questie", &[16001, 11507]),
            with("NoNumbers", &[]),
            with("MopThing", &[50500, 120007]),
        ];
        let mut pkgs = build_packages(&AppState::default(), &Catalog::default(), &folders);
        mark_wrong_edition(&mut pkgs, &folders, "forever", Some(16001));
        let flag = |n: &str| pkgs.iter().find(|p| p.name == n).unwrap().wrong_edition.clone();
        assert_eq!(flag("Leatrix_Plus").as_deref(), Some("Retail 12.0.7"));
        assert_eq!(flag("MopThing").as_deref(), Some("Mists Classic 5.5.0, Retail 12.0.7"));
        assert_eq!(flag("OldClassic"), None, "Classic Era addons load as out of date on Forever");
        assert_eq!(flag("Questie"), None);
        assert_eq!(flag("NoNumbers"), None, "can't tell, so no flag");

        // Another game: compared by the client's own number.
        let mut pkgs = build_packages(&AppState::default(), &Catalog::default(), &folders);
        mark_wrong_edition(&mut pkgs, &folders, "retail", Some(120007));
        assert_eq!(pkgs.iter().find(|p| p.name == "Leatrix_Plus").unwrap().wrong_edition, None);
        assert!(pkgs.iter().find(|p| p.name == "OldClassic").unwrap().wrong_edition.is_some());
    }

    fn grouped_folder(name: &str, deps: &[&str], group: &str) -> AddonFolder {
        AddonFolder { group: Some(group.into()), ..folder(name, deps, None) }
    }

    #[test]
    fn file_import_is_bounded_and_rejects_malformed_json() {
        let valid = br#"{"addonforge":1,"flavor":"forever","exported":0,"addons":[]}"#;
        assert!(read_import(&valid[..]).unwrap().addons.is_empty());
        assert!(read_import(&b"not json"[..]).is_err());
        let oversized = vec![b' '; SHARE_MAX_JSON as usize + 1];
        assert!(read_import(&oversized[..]).unwrap_err().contains("too big"));
        let mut file = read_import(&valid[..]).unwrap();
        file.addons = (0..=SHARE_MAX_ADDONS).map(|_| ExportItem {
            name: "Example".into(), key: "github:author/Example".into(),
            source: Some(Source::Github("author/Example".into())),
            version: None, folders: Vec::new(),
        }).collect();
        let json = serde_json::to_vec(&file).unwrap();
        assert!(read_import(&json[..]).unwrap_err().contains("too many"));
    }

    #[test]
    fn required_dependency_grouping_is_independent_of_scan_order() {
        let mut folders = dependency_folders();
        let first = build_packages(&AppState::default(), &dependency_catalog(), &folders);
        folders.reverse();
        let second = build_packages(&AppState::default(), &dependency_catalog(), &folders);
        assert_eq!(first.len(), 1);
        assert_eq!(second.len(), 1);
        let mut a = first[0].folders.clone();
        let mut b = second[0].folders.clone();
        a.sort(); b.sort();
        assert_eq!(a, b);
        assert_eq!(first[0].key, second[0].key);
    }

    fn dependency_catalog() -> Catalog {
        serde_json::from_str(r#"{"addons":[{
            "id":"atlas","name":"Atlas suite","github":"author/Atlas","folders":["Atlas"],
            "group_required_dependencies":true
        }]}"#).unwrap()
    }

    fn dependency_folders() -> Vec<AddonFolder> {
        let mut client = folder("Atlas", &["AtlasData"], None);
        client.version = Some("2.4".into());
        client.author = Some("Client author".into());
        let mut data = folder("AtlasData", &[], None);
        data.version = Some("7.1".into());
        data.author = Some("Data author".into());
        vec![client, data]
    }

    fn remote(version: &str) -> Remote {
        Remote {
            version: version.into(),
            download_url: "https://example.test/Atlas.zip".into(), filename: "Atlas.zip".into(),
            forever: Some(true), prerelease: false, file_id: None,
        }
    }


    #[test]
    fn source_installs_use_catalogue_identity_when_known() {
        let catalog = dependency_catalog();
        let mut state = AppState::default();
        let source = Source::Github("AUTHOR/aTlAs".into());
        assert_eq!(key_for_source(&catalog, &state, &source, None), "cat:atlas");
        assert_eq!(key_for_source(&catalog, &state, &source, Some("github:author/Atlas")), "cat:atlas");
        assert_eq!(key_for_source(&catalog, &state, &Source::Github("other/Atlas".into()), None), "github:other/Atlas");
        assert_eq!(key_for_source(&catalog, &state, &Source::Github("other/Atlas".into()), Some("custom:Atlas")), "custom:Atlas");
        assert_eq!(key_for_source(&catalog, &state, &Source::Wowi(123), None), "wowi:123");
        // A list can't install another repo under a catalogue addon's identity.
        assert_eq!(key_for_source(&catalog, &state, &Source::Github("other/Atlas".into()), Some("cat:atlas")), "github:other/Atlas");
        assert_eq!(key_for_source(&catalog, &state, &source, Some("cat:atlas")), "cat:atlas");

        let recorded = Installed {
            source: "github".into(), source_id: "Author/ATLAS".into(),
            folders: vec!["Atlas".into()], ..Default::default()
        };
        state.installed.insert("github:author/Atlas".into(), recorded.clone());
        assert_eq!(key_for_source(&catalog, &state, &source, None), "github:author/Atlas");
        state.installed.insert("cat:atlas".into(), recorded.clone());
        assert_eq!(key_for_source(&catalog, &state, &source, None), "cat:atlas");
        assert_eq!(key_for_source(&catalog, &state, &source, Some("github:author/Atlas")), "github:author/Atlas");
        state.installed.insert("folder:Atlas".into(), recorded);
        assert_eq!(key_for_source(&catalog, &state, &source, Some("folder:Atlas")), "folder:Atlas");
    }

    #[test]
    fn catalogue_opt_in_groups_required_dependencies_under_the_primary() {
        let mut folders = dependency_folders();
        folders.reverse();
        folders[1].dependencies = vec!["ATLASDATA".into()];
        let packages = build_packages(&AppState::default(), &dependency_catalog(), &folders);
        assert_eq!(packages.len(), 1);
        let package = &packages[0];
        assert_eq!(package.key, "cat:atlas");
        assert_eq!(package.name, "Atlas suite");
        assert_eq!(package.author.as_deref(), Some("Client author"));
        assert_eq!(package.installed_version.as_deref(), Some("2.4"));
        assert_eq!(package.source, Some(Source::Github("author/Atlas".into())));
        assert_eq!(package.folders, vec!["Atlas", "AtlasData"]);
        assert_eq!(installed_catalog_ids(packages), vec!["atlas"]);
    }

    #[test]
    fn required_dependency_grouping_is_disabled_by_default() {
        let catalog: Catalog = serde_json::from_str(r#"{"addons":[{
            "id":"atlas","name":"Atlas","folders":["Atlas"]
        }]}"#).unwrap();
        assert!(!catalog.addons[0].group_required_dependencies);
        let packages = build_packages(&AppState::default(), &catalog, &dependency_folders());
        assert_eq!(packages.len(), 2);
        assert_eq!(packages.iter().find(|p| p.key == "cat:atlas").unwrap().folders, vec!["Atlas"]);
    }

    #[test]
    fn opt_in_groups_only_direct_non_blizzard_dependencies() {
        let mut folders = dependency_folders();
        folders[0].dependencies.extend(["Blizzard_Shared".into(), "MissingData".into()]);
        folders[1].dependencies.push("SharedStorage".into());
        for name in ["Blizzard_Shared", "OptionalAddon", "SharedStorage"] {
            folders.push(folder(name, &[], None));
        }
        folders.push(folder("IndependentTool", &["AtlasData"], None));
        let packages = build_packages(&AppState::default(), &dependency_catalog(), &folders);
        assert_eq!(packages.len(), 5);
        let bundle = packages.iter().find(|p| p.key == "cat:atlas").unwrap();
        assert_eq!(bundle.folders, vec!["Atlas", "AtlasData"]);
        assert_eq!(bundle.missing_deps.len(), 1);
        assert_eq!(bundle.missing_deps[0].folder, "MissingData");
        assert_eq!(packages.iter().find(|p| p.key == "folder:IndependentTool").unwrap().folders, vec!["IndependentTool"]);
    }

    #[test]
    fn managed_package_keys_preserve_catalogue_membership() {
        for owner in ["cat:atlas", "github:author/Atlas", "folder:Atlas"] {
            let mut state = AppState::default();
            state.installed.insert(owner.into(), Installed {
                source: "github".into(), source_id: "author/Atlas".into(),
                folders: vec!["Atlas".into()], version: "recorded-release".into(), ..Default::default()
            });
            let packages = build_packages(&state, &dependency_catalog(), &dependency_folders());
            assert_eq!(packages.len(), 1);
            assert_eq!(packages[0].key, owner);
            assert_eq!(packages[0].folders, vec!["Atlas", "AtlasData"]);
            assert_eq!(packages[0].installed_version.as_deref(), Some("recorded-release"));
            let installed_ids = installed_catalog_ids(packages);
            assert_eq!(installed_ids, vec!["atlas"]);
        }
    }

    #[test]
    fn dependency_modules_use_existing_grouping() {
        let mut folders = dependency_folders();
        folders.push(grouped_folder("AtlasOptions", &["Atlas"], "Atlas"));
        folders.push(grouped_folder("AtlasDataOptions", &["AtlasData"], "AtlasData"));
        folders.push(grouped_folder("AtlasDataLayout", &["AtlasDataOptions"], "AtlasDataOptions"));
        folders.reverse();
        let packages = build_packages(&AppState::default(), &dependency_catalog(), &folders);
        assert_eq!(packages.len(), 1);
        assert_eq!(packages[0].folders, vec!["Atlas", "AtlasData", "AtlasDataLayout", "AtlasDataOptions", "AtlasOptions"]);
        assert_eq!(packages[0].installed_version.as_deref(), Some("2.4"));
    }

    #[test]
    fn required_dependency_grouping_preserves_existing_module_ownership() {
        for owner in ["catalogue", "managed", "standalone"] {
            for hint in ["part_of", "group", "stem"] {
                let mut catalog = dependency_catalog();
                let mut state = AppState::default();
                let expected_key = match owner {
                    "catalogue" => {
                        catalog.addons.push(serde_json::from_str(r#"{
                            "id":"other","name":"Other addon","folders":["OtherRoot"]
                        }"#).unwrap());
                        "cat:other"
                    }
                    "managed" => {
                        state.installed.insert("github:provider/Other".into(), Installed {
                            source: "github".into(), source_id: "provider/Other".into(),
                            folders: vec!["OtherRoot".into()], ..Default::default()
                        });
                        "github:provider/Other"
                    }
                    _ => "folder:OtherRoot",
                };
                let module_name = if hint == "stem" { "OtherRoot_Data" } else { "SharedData" };
                let options_name = format!("{module_name}Options");
                let mut module = folder(module_name, &["OtherRoot"], None);
                match hint {
                    "part_of" => module.part_of = Some("OtherRoot".into()),
                    "group" => module.group = Some("OtherRoot".into()),
                    _ => {}
                }
                let folders = vec![
                    folder("Atlas", &[module_name], None),
                    module,
                    grouped_folder(&options_name, &[module_name], module_name),
                    folder("OtherRoot", &[], None),
                ];
                let packages = build_packages(&state, &catalog, &folders);
                assert_eq!(packages.len(), 2, "{owner}: {hint}");
                let bundle = packages.iter().find(|p| p.key == "cat:atlas").unwrap();
                assert_eq!(bundle.folders, vec!["Atlas"], "{owner}: {hint}");
                let other = packages.iter().find(|p| p.key == expected_key).unwrap();
                assert_eq!(other.folders, vec!["OtherRoot".to_string(), module_name.into(), options_name]);
                let protected = protected_package_folders(&state, &packages, &bundle.key);
                assert_eq!(protected.get(&module_name.to_ascii_lowercase()).map(String::as_str), Some(expected_key));
            }
        }
    }

    #[test]
    fn dependency_alone_does_not_identify_a_bundle() {
        let mut catalog = dependency_catalog();
        let mut folders = dependency_folders()[1..].to_vec();
        let packages = build_packages(&AppState::default(), &catalog, &folders);
        assert_eq!(packages.len(), 1);
        assert_eq!(packages[0].key, "folder:AtlasData");
        assert_eq!(packages[0].name, "AtlasData");
        assert_eq!(packages[0].installed_version.as_deref(), Some("7.1"));
        assert!(packages[0].catalog_id.is_none());
        assert!(packages[0].source.is_none());
        assert!(installed_catalog_ids(packages).is_empty());

        // Another identity folder cannot activate grouping without the primary.
        catalog.addons[0].folders.push("AtlasOptions".into());
        folders.push(folder("AtlasOptions", &["AtlasData"], None));
        let packages = build_packages(&AppState::default(), &catalog, &folders);
        assert_eq!(packages.len(), 2);
        assert_eq!(packages.iter().find(|p| p.key == "folder:AtlasData").unwrap().folders, vec!["AtlasData"]);
    }

    #[test]
    fn identified_dependencies_remain_independent() {
        for catalogued in [false, true] {
            let mut catalog = dependency_catalog();
            let mut folders = dependency_folders();
            let expected = if catalogued {
                catalog.addons.push(serde_json::from_str(r#"{
                    "id":"atlas-data","name":"Atlas Data","folders":["AtlasData"]
                }"#).unwrap());
                "cat:atlas-data"
            } else {
                folders[1].wago = Some("data-project".into());
                "wago:data-project"
            };
            let packages = build_packages(&AppState::default(), &catalog, &folders);
            assert_eq!(packages.len(), 2);
            assert_eq!(packages.iter().find(|p| p.key == "cat:atlas").unwrap().folders, vec!["Atlas"]);
            assert_eq!(packages.iter().find(|p| p.key == expected).unwrap().folders, vec!["AtlasData"]);
        }
    }

    #[test]
    fn ambiguous_required_dependencies_stay_independent() {
        let mut catalog = dependency_catalog();
        catalog.addons.push(serde_json::from_str(r#"{
            "id":"survey","name":"Survey","folders":["Survey"],"group_required_dependencies":true
        }"#).unwrap());
        let mut folders = dependency_folders();
        folders.push(folder("Survey", &["AtlasData"], None));
        for _ in 0..2 {
            let packages = build_packages(&AppState::default(), &catalog, &folders);
            assert_eq!(packages.len(), 3);
            assert_eq!(packages.iter().find(|p| p.key == "folder:AtlasData").unwrap().folders, vec!["AtlasData"]);
            catalog.addons.reverse();
        }
    }

    #[test]
    fn grouped_packages_use_recorded_provider_versions_for_updates() {
        // A package recorded as installed from Wago keeps its recorded version
        // but is checked against the catalogue's GitHub source now (build 25).
        for (kind, id, installed, available, expect_kind, expect_id) in [
            ("github", "author/Atlas", "Atlas-v2.4+v7.1", "Atlas-v2.4+v7.2", "github", "author/Atlas"),
            ("wago", "atlas-project", "v2.4+v7.1", "v2.4+v7.2", "github", "author/Atlas"),
        ] {
            let mut state = AppState::default();
            state.installed.insert("cat:atlas".into(), Installed {
                source: kind.into(), source_id: id.into(), version: installed.into(),
                folders: vec!["Atlas".into(), "AtlasData".into()], ..Default::default()
            });
            let package = build_packages(&state, &dependency_catalog(), &dependency_folders()).pop().unwrap();
            assert_eq!(package.installed_version.as_deref(), Some(installed));
            assert_eq!(package.source, Source::from_parts(expect_kind, expect_id));
            for (version, update) in [(installed, false), (available, true)] {
                let mut checked = package.clone();
                apply_remote(&mut checked, remote(version), None);
                assert_eq!(checked.update_available, update, "{kind}: {version}");
                assert_eq!(checked.status, if update { "update" } else { "ok" });
                assert_eq!(checked.remote_version.as_deref(), Some(version));
            }
        }
    }

    #[test]
    fn questie_bundle_checks_both_manual_versions_and_preserves_ownership() {
        let catalog = catalog::bundled();
        let mut questie = folder("Questie", &[], None);
        questie.version = Some("12.6.0".into());
        let mut database = folder("QuestieDB", &[], None);
        database.version = Some("1.0.10".into());
        let mut state = AppState::default();
        let folders = [database, questie];

        let packages = build_packages(&state, &catalog, &folders);
        assert_eq!(packages.len(), 1);
        let mut package = packages.into_iter().next().unwrap();
        assert_eq!(package.key, "cat:questie");
        assert_eq!(package.folders, ["Questie", "QuestieDB"]);
        assert_eq!(package.installed_version.as_deref(), Some("12.6.0"));
        apply_remote(&mut package, remote("Questie-v12.6.0+v1.0.10"), None);
        assert_eq!(package.status, "ok");
        apply_remote(&mut package, remote("Questie-v12.6.0+v1.0.11"), None);
        assert_eq!(package.status, "update");

        let packages = build_packages(&state, &catalog, &folders[..1]);
        assert_eq!(packages[0].key, "folder:QuestieDB");

        let legacy_key = "github:questie/questie";
        state.installed.insert(legacy_key.into(), Installed {
            source: "github".into(), source_id: "Questie/Questie".into(),
            version: "Questie-v12.6.0+v1.0.10".into(),
            folders: vec!["Questie".into()], ..Default::default()
        });
        let packages = build_packages(&state, &catalog, &folders);
        assert_eq!(packages.len(), 1);
        assert_eq!(packages[0].key, legacy_key);
        assert!(!protected_package_folders(&state, &packages, legacy_key).contains_key("questiedb"));

        let db_key = "github:questie/questiedb";
        state.installed.insert(db_key.into(), Installed {
            source: "github".into(), source_id: "Questie/QuestieDB".into(),
            folders: vec!["QuestieDB".into()], ..Default::default()
        });
        let packages = build_packages(&state, &catalog, &folders);
        assert_eq!(packages.len(), 2);
        assert_eq!(packages.iter().find(|p| p.key == db_key).unwrap().name, "QuestieDB");
        let protected = protected_package_folders(&state, &packages, legacy_key);
        assert_eq!(protected.get("questiedb").map(String::as_str), Some(db_key));
    }

    #[test]
    fn independently_managed_dependencies_keep_their_source_version_and_folders() {
        for owner in ["github:provider/AtlasData", "folder:AtlasData"] {
            let mut state = AppState::default();
            state.installed.insert(owner.into(), Installed {
                source: "github".into(), source_id: "provider/AtlasData".into(),
                version: "provider-8".into(), folders: vec!["AtlasData".into()],
                ..Default::default()
            });
            let mut folders = dependency_folders();
            folders[1].group = Some("Atlas".into());
            folders[1].dependencies = vec!["Atlas".into()];
            folders.push(grouped_folder("AtlasDataOptions", &["AtlasData"], "AtlasData"));
            let packages = build_packages(&state, &dependency_catalog(), &folders);
            assert_eq!(packages.len(), 2, "{owner}");
            let bundle = packages.iter().find(|p| p.key == "cat:atlas").unwrap();
            assert_eq!(bundle.folders, vec!["Atlas"]);
            let provider = packages.iter().find(|p| p.key == owner).unwrap();
            assert_eq!(provider.folders, vec!["AtlasData", "AtlasDataOptions"]);
            assert_eq!(provider.installed_version.as_deref(), Some("provider-8"));
            assert_eq!(provider.source, Some(Source::Github("provider/AtlasData".into())));
            assert!(provider.managed);
            let protected = protected_package_folders(&state, &packages, &bundle.key);
            assert_eq!(protected.get("atlasdata").map(String::as_str), Some(owner));
            assert!(!protected.contains_key("atlas"));
        }
    }

    #[test]
    fn installing_missing_dependencies_transfers_ownership_and_allows_later_updates() {
        use std::fs;
        use std::io::Write;

        let root = std::env::temp_dir().join(format!("af-transfer-{}-{}", std::process::id(), state::now_secs()));
        let addons = root.join("Interface").join("AddOns");
        fs::create_dir_all(addons.join("OtherData")).unwrap();
        fs::write(addons.join("OtherData").join("OtherData.toc"), "## Version: 7.1\n").unwrap();
        fs::write(addons.join("OtherData").join("keep.lua"), "keep other data").unwrap();
        let partial_owner = "github:provider/AtlasData";
        let stale_owner = "folder:AtlasLayout";
        let mut state = AppState::default();
        state.installed.insert(partial_owner.into(), Installed {
            source: "github".into(), source_id: "provider/AtlasData".into(),
            version: "provider-7.1".into(), folders: vec!["AtlasData".into(), "OtherData".into()],
            installed_at: 11,
        });
        state.installed.insert(stale_owner.into(), Installed {
            folders: vec!["aTlAsLaYoUt".into()], ..Default::default()
        });
        state.installed.insert("folder:Absent".into(), Installed {
            folders: vec!["Absent".into()], ..Default::default()
        });
        state.pinned.insert(stale_owner.into());
        state.pinned.insert(partial_owner.into());
        state.ignored.insert(stale_owner.into());
        state.ignored.insert("folder:Absent".into());
        let pinned = state.pinned.clone();
        let ignored = state.ignored.clone();
        let catalog = dependency_catalog();

        for (release, data_version) in [("Atlas-v2.4+v7.1", "7.1"), ("Atlas-v2.4+v7.2", "7.2")] {
            let packages = build_packages(&state, &catalog, &wow::scan_addons(&root));
            let protected = protected_package_folders(&state, &packages, "cat:atlas");
            let zip_path = root.join("release.zip");
            let mut archive = zip::ZipWriter::new(fs::File::create(&zip_path).unwrap());
            for (name, contents) in [
                ("Atlas/Atlas.toc", "## Version: 2.4\n## RequiredDeps: AtlasData, AtlasLayout\n".into()),
                ("AtlasData/AtlasData.toc", format!("## Version: {data_version}\n")),
                ("AtlasData/data.lua", format!("database {data_version}")),
                ("AtlasLayout/AtlasLayout.toc", "## Version: 1\n".into()),
            ] {
                archive.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
                archive.write_all(contents.as_bytes()).unwrap();
            }
            archive.finish().unwrap();
            let mut folders = install::place(&zip_path, &addons, &protected).unwrap().folders;
            folders.sort();
            assert_eq!(folders, vec!["Atlas", "AtlasData", "AtlasLayout"]);
            assert_eq!(fs::read_to_string(addons.join("AtlasData").join("data.lua")).unwrap(), format!("database {data_version}"));
            let installed = Installed {
                source: "github".into(), source_id: "author/Atlas".into(),
                version: release.into(), folders, installed_at: 22,
            };
            record_install(&mut state, "cat:atlas", &installed);

            let remaining = &state.installed[partial_owner];
            assert_eq!(remaining.folders, vec!["OtherData"]);
            assert_eq!(remaining.source, "github");
            assert_eq!(remaining.source_id, "provider/AtlasData");
            assert_eq!(remaining.version, "provider-7.1");
            assert_eq!(remaining.installed_at, 11);
            assert!(!state.installed.contains_key(stale_owner));
            assert_eq!(state.installed["folder:Absent"].folders, vec!["Absent"]);
            assert_eq!(state.installed.len(), 3);
            assert_eq!(state.pinned, pinned);
            assert_eq!(state.ignored, ignored);
            assert_eq!(fs::read_to_string(addons.join("OtherData").join("keep.lua")).unwrap(), "keep other data");

            let packages = build_packages(&state, &catalog, &wow::scan_addons(&root));
            assert_eq!(packages.len(), 2);
            let mut bundle = packages.into_iter().find(|p| p.key == "cat:atlas").unwrap();
            assert_eq!(bundle.folders, vec!["Atlas", "AtlasData", "AtlasLayout"]);
            assert_eq!(bundle.source, Some(Source::Github("author/Atlas".into())));
            assert_eq!(bundle.installed_version.as_deref(), Some(release));
            assert!(bundle.missing_deps.is_empty());
            apply_remote(&mut bundle, remote(release), None);
            assert!(!bundle.update_available);
            assert_eq!(bundle.status, "ok");
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn single_addon_updates_keep_legacy_version_matching() {
        let mut package = build_packages(&AppState::default(), &Catalog::default(), &[folder("Single", &[], None)]).pop().unwrap();
        apply_remote(&mut package, remote("v1.0"), None);
        assert_eq!(package.status, "ok");
        assert!(!package.update_available);
        apply_remote(&mut package, remote("1.1"), None);
        assert_eq!(package.status, "update");
        assert!(package.update_available);
    }

    #[test]
    fn group_and_required_dependency_group_ellesmere_modules() {
        let mut core = folder("EllesmereUI", &[], None);
        core.wago = Some("ZKbxbRN1".into());
        core.version = Some("9.6.7".into());
        let folders = vec![
            core,
            grouped_folder("EllesmereUIActionBars", &["EllesmereUI"], "EllesmereUI"),
            grouped_folder("EllesmereUILocales", &["ELLESMEREUI"], "ellesmereui"),
            grouped_folder("EllesmereUIOptions", &["EllesmereUI"], "EllesmereUI"),
        ];
        let pkgs = build_packages(&AppState::default(), &Catalog::default(), &folders);
        assert_eq!(pkgs.len(), 1);
        assert_eq!(pkgs[0].key, "wago:ZKbxbRN1", "the Wago id still names the package");
        assert_eq!(pkgs[0].name, "EllesmereUI");
        assert_eq!(pkgs[0].source, None, "but Wago is not a source any more");
        assert_eq!(pkgs[0].installed_version.as_deref(), Some("9.6.7"));
        assert_eq!(pkgs[0].folders, vec![
            "EllesmereUI", "EllesmereUIActionBars", "EllesmereUILocales", "EllesmereUIOptions",
        ]);
    }

    #[test]
    fn retired_catalogue_entry_hands_its_folder_to_the_new_owner() {
        let catalog: Catalog = serde_json::from_str(r#"{"addons":[
            {"id":"questie","name":"Questie","github":"Questie/Questie",
             "folders":["Questie","QuestieDB","QuestieTrace","LiveShared"]},
            {"id":"live-entry","name":"Live","github":"a/live","folders":["LiveShared"]}
        ]}"#).unwrap();
        let mut st = AppState::default();
        let rec = |folders: &[&str]| Installed {
            source: "github".into(), source_id: "x/y".into(), version: "1".into(),
            folders: folders.iter().map(|f| f.to_string()).collect(), installed_at: 0,
        };
        // questie-trace was removed from the catalogue; its record remains.
        st.installed.insert("cat:questie-trace".into(), rec(&["QuestieTrace"]));
        st.installed.insert("curse:1".into(), rec(&["QuestieDB"]));
        st.installed.insert("cat:live-entry".into(), rec(&["LiveShared"]));
        let mut protected = protected_package_folders(&st, &[], "cat:questie");
        let questie = catalog.addons.iter().find(|e| e.id == "questie");
        release_retired_entry_folders(&mut protected, &st, &catalog, questie);
        assert!(!protected.contains_key("questietrace"), "the retired entry gives way");
        assert_eq!(protected.get("questiedb").map(String::as_str), Some("curse:1"), "a CurseForge install stays protected");
        assert_eq!(protected.get("liveshared").map(String::as_str), Some("cat:live-entry"), "a live entry stays protected");
        // Nothing is released for an install that has no catalogue entry.
        let mut other = protected_package_folders(&st, &[], "github:x/y");
        release_retired_entry_folders(&mut other, &st, &catalog, None);
        assert!(other.contains_key("questietrace"));
        // Once Questie is placed, its record takes the folder and the stale one goes.
        record_install(&mut st, "cat:questie", &rec(&["Questie", "QuestieDB", "QuestieTrace"]));
        assert!(!st.installed.contains_key("cat:questie-trace"));
    }

    mod questie_trace {
        use super::*;
        use std::{fs, io::Write};

        const RETIRED: &str = "cat:questie-trace";
        const QUESTIE: &str = "cat:questie";
        const TRACE_TOC: &str = "## Title: QuestieTrace\n## Version: 1\n## Author: Questie\n\
            ## Notes: Collects quest data\n## Category: Quests\n## Interface: 16001\n";

        fn fixture(case: &str, extra: &str) -> PathBuf {
            let root = std::env::temp_dir().join(format!("af-trace-{case}-{}", std::process::id()));
            let trace = root.join("Interface/AddOns/QuestieTrace");
            fs::create_dir_all(&trace).unwrap();
            fs::write(trace.join("QuestieTrace.toc"), format!("{TRACE_TOC}{extra}")).unwrap();
            fs::write(trace.join("local.lua"), "keep this file").unwrap();
            root
        }

        fn add_questie(root: &Path, st: &mut AppState) {
            let dir = root.join("Interface/AddOns/Questie");
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("Questie.toc"), "## Title: Questie\n## Version: 1\n## RequiredDeps: QuestieTrace\n").unwrap();
            st.installed.insert(QUESTIE.into(), Installed {
                source: "github".into(), source_id: "Questie/Questie".into(),
                folders: vec!["Questie".into()], version: "1".into(), ..Default::default()
            });
        }

        fn retired_pair(root: &Path) -> AppState {
            let mut st = AppState::default();
            st.select_install(root.to_str().unwrap().into());
            add_questie(root, &mut st);
            st.installed.insert(RETIRED.into(), Installed {
                source: "github".into(), source_id: "Questie/QuestieTrace".into(),
                folders: vec!["QuestieTrace".into()], version: "1".into(), ..Default::default()
            });
            st
        }

        fn fixture_app(st: &AppState) -> App {
            App {
                client: reqwest::Client::builder().no_proxy().build().unwrap(),
                state: Mutex::new(st.clone()),
                catalog: Mutex::new(Some((catalog::bundled(), "fixture"))),
                stats: Mutex::new(None),
                icon_cache: Mutex::new(HashMap::new()),
            }
        }

        fn install_bundle(root: &Path, st: &mut AppState) -> anyhow::Result<()> {
            install_bundle_with(root, st, |name| format!("## Title: {name}\n## Version: 2"))
        }

        fn install_bundle_with(root: &Path, st: &mut AppState, toc: impl Fn(&str) -> String) -> anyhow::Result<()> {
            let zip = root.join("bundle.zip");
            let mut archive = zip::ZipWriter::new(fs::File::create(&zip)?);
            for name in ["Questie", "QuestieDB", "QuestieTrace"] {
                archive.start_file(format!("{name}/{name}.toc"), zip::write::SimpleFileOptions::default())?;
                writeln!(archive, "{}", toc(name))?;
            }
            archive.finish()?;
            let src = Source::Github("Questie/Questie".into());
            let _lock = install::lock_addons(&root.join("Interface/AddOns"))?;
            let placed = place_package_locked(&zip, root.to_str().unwrap(), st, &catalog::bundled(), QUESTIE, &src)?;
            record_placement(st, QUESTIE, &Installed {
                source: src.kind().into(), source_id: src.id(), version: "2".into(),
                folders: placed.folders, ..Default::default()
            }, placed.questie_trace_marker);
            Ok(())
        }

        fn assert_blocked(root: &Path, st: &mut AppState, owner: &str) {
            let before = serde_json::to_value(&*st).unwrap();
            let error = install_bundle(root, st).unwrap_err().to_string();
            assert_eq!(error, format!("cannot replace addon folder QuestieTrace: it belongs to {owner}"));
            assert_eq!(serde_json::to_value(&*st).unwrap(), before);
            let dir = root.join("Interface/AddOns");
            assert_eq!(fs::read_to_string(dir.join("QuestieTrace/local.lua")).unwrap(), "keep this file");
            assert!(!dir.join("QuestieDB").exists());
            if st.installed.contains_key(QUESTIE) {
                assert!(fs::read_to_string(dir.join("Questie/Questie.toc")).unwrap().contains("## Version: 1"));
            } else {
                assert!(!dir.join("Questie").exists());
            }
        }

        fn check_legacy_switch(case: &str, bundle: bool, extra: &str, owner: &str) {
            let first = fixture(&format!("{case}-first"), "");
            let mut original = retired_pair(&first);
            if bundle {
                install_bundle(&first, &mut original).unwrap();
            }
            let second = fixture(case, extra);
            add_questie(&second, &mut AppState::default());
            // The old selector changed only the path. Use the old wire format even
            // when the current app writes additional evidence of folder ownership.
            let legacy = serde_json::json!({
                "install_path": second,
                "installed": original.installed,
                "pinned": ["cat:other"]
            });
            fs::write(second.join("state.json"), serde_json::to_vec(&legacy).unwrap()).unwrap();
            let mut st = AppState::load_from(&second);
            assert_eq!(st.install_path.as_deref(), second.to_str());
            assert!(st.pinned.contains("cat:other"));

            let error = install_bundle(&second, &mut st).unwrap_err().to_string();
            assert_eq!(error, format!("cannot replace addon folder QuestieTrace: it belongs to {owner}"));
            let addons = second.join("Interface/AddOns");
            assert_eq!(fs::read_to_string(addons.join("QuestieTrace/local.lua")).unwrap(), "keep this file");
            assert!(fs::read_to_string(addons.join("Questie/Questie.toc")).unwrap().contains("## Version: 1"));
            assert!(!addons.join("QuestieDB").exists());

            // Neither row may offer permanent removal, even after saving the migration.
            st.save_to(&second).unwrap();
            let st = AppState::load_from(&second);
            assert!(st.installed.is_empty());
            let rows = build_packages(&st, &catalog::bundled(), &wow::scan_addons(&second));
            assert!(rows.iter().all(|p| !p.managed));
            assert_eq!(rows.iter().find(|p| p.key == QUESTIE).unwrap().folders, ["Questie"]);
            assert_eq!(rows.iter().find(|p| p.key == owner).unwrap().folders, ["QuestieTrace"]);
            fs::remove_dir_all(first).unwrap();
            fs::remove_dir_all(second).unwrap();
        }

        #[test]
        fn legacy_switch_retired_record_cannot_claim_idless_trace() {
            check_legacy_switch("legacy-retired", false, "", "folder:QuestieTrace");
        }

        #[test]
        fn legacy_switch_retired_record_cannot_claim_curse_trace() {
            check_legacy_switch("legacy-retired-cf", false, "## X-Curse-Project-ID: 1695789\n", "curse:1695789");
        }

        #[test]
        fn legacy_switch_bundle_record_cannot_claim_idless_trace() {
            check_legacy_switch("legacy-bundle", true, "", "folder:QuestieTrace");
        }

        #[test]
        fn legacy_switch_bundle_record_cannot_claim_curse_trace() {
            check_legacy_switch("legacy-bundle-cf", true, "## X-Curse-Project-ID: 1695789\n", "curse:1695789");
        }

        #[test]
        fn retired_trace_handover_is_local_to_the_selected_game() {
            let first = fixture("retired-first", "");
            let second = fixture("retired-second", "");
            let settings = first.join("settings");
            // The old settings format has just the selected path and its records.
            retired_pair(&first).save_to(&settings).unwrap();
            let mut st = AppState::load_from(&settings);
            st.select_install(second.to_str().unwrap().into());
            st.save_to(&settings).unwrap();
            let mut st = AppState::load_from(&settings);
            assert!(st.installed.is_empty());
            assert_blocked(&second, &mut st, "folder:QuestieTrace");
            st.select_install(first.to_str().unwrap().into());
            assert!(st.installed.contains_key(RETIRED));
            install_bundle(&first, &mut st).unwrap();
            assert!(!st.installed.contains_key(RETIRED));
            fs::remove_dir_all(first).unwrap();
            fs::remove_dir_all(second).unwrap();
        }

        #[test]
        fn a_recorded_bundle_cannot_claim_another_games_trace() {
            let first = fixture("bundle-first", "");
            let second = fixture("bundle-second", "## X-Curse-Project-ID: 1695789\n");
            let mut st = retired_pair(&first);
            install_bundle(&first, &mut st).unwrap();
            st.select_install(second.to_str().unwrap().into());
            // Questie itself also exists here, but it was installed manually.
            add_questie(&second, &mut AppState::default());
            let rows = build_packages(&st, &catalog::bundled(), &wow::scan_addons(&second));
            assert_eq!(rows.iter().find(|p| p.key == QUESTIE).unwrap().folders, ["Questie"]);
            let addons = second.join("Interface/AddOns");
            for _ in 0..2 {
                let error = install_bundle(&second, &mut st).unwrap_err().to_string();
                assert_eq!(error, "cannot replace addon folder QuestieTrace: it belongs to curse:1695789");
                assert!(st.installed.is_empty());
                assert_eq!(fs::read_to_string(addons.join("QuestieTrace/local.lua")).unwrap(), "keep this file");
                assert!(!addons.join("QuestieDB").exists());
                st.select_install(first.to_str().unwrap().into());
                install_bundle(&first, &mut st).unwrap();
                st.select_install(second.to_str().unwrap().into());
            }
            fs::remove_dir_all(first).unwrap();
            fs::remove_dir_all(second).unwrap();
        }

        #[tokio::test]
        async fn switching_games_during_an_install_never_transfers_its_claims() {
            let first = fixture("in-flight-first", "");
            let second = fixture("in-flight-second", "");
            let mut st = retired_pair(&first);
            let app = fixture_app(&st);
            let rows = scan_packages(&app).await.unwrap();
            let trace = rows.iter().find(|p| p.key == RETIRED).unwrap();
            app.state.lock().await.select_install(second.to_str().unwrap().into());
            let error = install_from(&app, &st, RETIRED, trace.source.as_ref().unwrap(), None, false).await.unwrap_err();
            assert!(error.contains("selected game changed"));
            // The disk selection is checked again under the lock after download.
            let error = install_bundle(&second, &mut st).unwrap_err().to_string();
            assert!(error.contains("selected game changed"));
            // If the selection changes after placement, its record still goes to the first game.
            st.select_install(second.to_str().unwrap().into());
            st.change_install(first.to_str().unwrap(), |st| record_install(st, QUESTIE, &Installed {
                folders: vec!["Questie".into(), "QuestieTrace".into()], ..Default::default()
            }));
            assert_eq!(st.install_path.as_deref(), second.to_str());
            assert_blocked(&second, &mut st, "folder:QuestieTrace");
            st.select_install(first.to_str().unwrap().into());
            assert!(!st.installed.contains_key(RETIRED));
            assert_eq!(st.installed[QUESTIE].folders, ["Questie", "QuestieTrace"]);
            fs::remove_dir_all(first).unwrap();
            fs::remove_dir_all(second).unwrap();
        }

        #[tokio::test]
        async fn cached_database_match_protects_the_same_folders_at_scan_and_placement() {
            let root = std::env::temp_dir().join(format!("af-fingerprint-db-{}", std::process::id()));
            let install = root.to_str().unwrap();
            let addons = addons_dir(install);
            for name in ["Questie", "QuestieDB"] {
                let dir = addons.join(name);
                fs::create_dir_all(&dir).unwrap();
                fs::write(dir.join(format!("{name}.toc")), format!("## Title: {name}\n## Version: 1\n")).unwrap();
            }
            let local = addons.join("QuestieDB/local.lua");
            fs::write(&local, "keep this file").unwrap();
            let mut st = AppState::default();
            st.select_install(install.into());
            let cat = catalog::bundled();
            assert_eq!(build_packages(&st, &cat, &wow::scan_addons(&root)).len(), 1);
            let asked = [("QuestieDB".into(), 123)];
            let hit = FolderMatch { mod_id: 555, file_name: "QuestieDB.zip".into() };
            sources::curseforge::remember_matches(install, &asked, HashMap::from([("questiedb".into(), hit)]));
            assert!(sources::curseforge::folder_match(root.join("other").to_str().unwrap(), "QuestieDB").is_none());
            for pin in [true, false] {
                if pin {
                    st.pinned.insert("curse:555".into());
                } else {
                    st.pinned.clear();
                    st.ignored.insert("curse:555".into());
                }
                let rows = scan_packages(&fixture_app(&st)).await.unwrap();
                let db = rows.iter().find(|p| p.key == "curse:555").unwrap();
                assert_eq!(db.folders, ["QuestieDB"]);
                assert_eq!((db.pinned, db.ignored), (pin, !pin));
                let before = serde_json::to_value(&st).unwrap();
                let error = install_bundle(&root, &mut st).unwrap_err().to_string();
                assert_eq!(error, "cannot replace addon folder QuestieDB: it belongs to curse:555");
                assert_eq!(serde_json::to_value(&st).unwrap(), before);
                assert_eq!(fs::read_to_string(&local).unwrap(), "keep this file");
                assert!(fs::read_to_string(addons.join("Questie/Questie.toc")).unwrap().contains("## Version: 1"));
                assert!(!addons.join("QuestieTrace").exists());
            }
            sources::curseforge::remember_matches(install, &asked, HashMap::new());
            fs::remove_dir_all(root).unwrap();
        }

        async fn check_database_hold_after_restart(pin: bool) {
            let root = std::env::temp_dir().join(format!("af-db-hold-{pin}-{}", std::process::id()));
            let settings = root.join("settings");
            let first = root.join("first");
            let second = root.join("second");
            for game in [&first, &second] {
                for name in ["Questie", "QuestieDB"] {
                    let dir = game.join("Interface/AddOns").join(name);
                    fs::create_dir_all(&dir).unwrap();
                    fs::write(dir.join(format!("{name}.toc")), format!("## Title: {name}\n## Version: 1\n")).unwrap();
                }
            }
            let install = first.to_str().unwrap();
            let addons = addons_dir(install);
            let local = addons.join("QuestieDB/local.lua");
            fs::write(&local, "keep this file").unwrap();
            let mut st = AppState::default();
            st.select_install(install.into());
            let asked = [("QuestieDB".into(), fingerprint::folder_fingerprint(&addons.join("QuestieDB")).unwrap())];
            let hit = FolderMatch { mod_id: 555, file_name: "QuestieDB.zip".into() };
            sources::curseforge::remember_matches(install, &asked, HashMap::from([("questiedb".into(), hit)]));
            let rows = scan_packages(&fixture_app(&st)).await.unwrap();
            let db = rows.iter().find(|p| p.key == "curse:555").unwrap();
            assert_eq!(db.folders, ["QuestieDB"]);
            let held = if pin { &mut st.pinned } else { &mut st.ignored };
            held.insert(db.key.clone());
            st.save_to(&settings).unwrap();

            // Restart with no lookup result, then switch games and return.
            sources::curseforge::remember_matches(install, &asked, HashMap::new());
            let mut st = AppState::load_from(&settings);
            st.select_install(second.to_str().unwrap().into());
            st.save_to(&settings).unwrap();
            let rows = scan_packages(&fixture_app(&st)).await.unwrap();
            assert_eq!(rows.iter().find(|p| p.key == QUESTIE).unwrap().folders, ["Questie", "QuestieDB"]);
            let mut st = AppState::load_from(&settings);
            st.select_install(install.into());
            st.save_to(&settings).unwrap();
            let rows = scan_packages(&fixture_app(&st)).await.unwrap();
            let before = serde_json::to_value(&st).unwrap();
            let error = install_bundle(&first, &mut st).unwrap_err().to_string();
            assert_eq!(error, "cannot replace addon folder QuestieDB: it belongs to curse:555");
            assert_eq!(serde_json::to_value(&st).unwrap(), before);
            assert_eq!(fs::read_to_string(&local).unwrap(), "keep this file");
            assert!(fs::read_to_string(addons.join("Questie/Questie.toc")).unwrap().contains("## Version: 1"));
            assert!(!addons.join("QuestieTrace").exists());
            let db = rows.iter().find(|p| p.key == "curse:555").unwrap();
            assert_eq!(db.folders, ["QuestieDB"]);
            assert_eq!((db.pinned, db.ignored), (pin, !pin));
            assert!(!db.managed);

            // A later match for the whole bundle must not undo the saved hold.
            let bundle = FolderMatch { mod_id: 334372, file_name: "Questie.zip".into() };
            sources::curseforge::remember_matches(install, &asked, HashMap::from([("questiedb".into(), bundle)]));
            assert_eq!(install_bundle(&first, &mut st).unwrap_err().to_string(), error);
            assert_eq!(fs::read_to_string(&local).unwrap(), "keep this file");
            sources::curseforge::remember_matches(install, &asked, HashMap::new());

            // Releasing the last hold must not leave a permanent ownership claim.
            st.pinned.remove(&db.key);
            st.ignored.remove(&db.key);
            st.save_to(&settings).unwrap();
            let mut st = AppState::load_from(&settings);
            install_bundle(&first, &mut st).unwrap();
            fs::remove_dir_all(root).unwrap();
        }

        #[tokio::test]
        async fn pinned_fingerprint_only_questiedb_survives_restart_and_game_switch() {
            check_database_hold_after_restart(true).await;
        }

        #[tokio::test]
        async fn ignored_fingerprint_only_questiedb_survives_restart_and_game_switch() {
            check_database_hold_after_restart(false).await;
        }

        #[test]
        fn retired_trace_keeps_its_identity_until_the_bundle_is_placed() {
            let root = fixture("handover", "");
            let mut st = retired_pair(&root);
            let before = build_packages(&st, &catalog::bundled(), &wow::scan_addons(&root));
            assert_eq!(before.len(), 2);
            let trace = before.iter().find(|p| p.key == RETIRED).unwrap();
            assert_eq!(trace.name, "QuestieTrace");
            assert_eq!(trace.source, Some(Source::Github("Questie/QuestieTrace".into())));
            assert_eq!(installed_catalog_ids(before), ["questie"]);
            // After handover a later bundle can update its own Trace folder.
            for _ in 0..2 {
                install_bundle(&root, &mut st).unwrap();
                assert!(!st.installed.contains_key(RETIRED));
                let rows = build_packages(&st, &catalog::bundled(), &wow::scan_addons(&root));
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].key, QUESTIE);
                assert_eq!(rows[0].folders, ["Questie", "QuestieDB", "QuestieTrace"]);
                assert_eq!(rows[0].installed_version.as_deref(), Some("2"));
            }
            fs::remove_dir_all(root).unwrap();
        }

        #[test]
        fn pinned_retired_trace_blocks_the_bundle() {
            let root = fixture("pinned", "");
            let mut st = retired_pair(&root);
            st.pinned.insert(RETIRED.into());
            assert_blocked(&root, &mut st, "cat:questie-trace (pinned)");
            fs::remove_dir_all(root).unwrap();
        }

        #[test]
        fn ignored_retired_trace_blocks_the_bundle() {
            let root = fixture("ignored", "");
            let mut st = retired_pair(&root);
            st.ignored.insert(RETIRED.into());
            assert_blocked(&root, &mut st, "cat:questie-trace (ignored)");
            fs::remove_dir_all(root).unwrap();
        }

        fn check_standalone(case: &str, extra: &str, key: &str) {
            let root = fixture(case, extra);
            let mut st = AppState::default();
            st.select_install(root.to_str().unwrap().into());
            let rows = build_packages(&st, &catalog::bundled(), &wow::scan_addons(&root));
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].key, key);
            assert_eq!(rows[0].name, "QuestieTrace");
            assert!(!matches!(rows[0].source, Some(Source::Github(_))));
            assert!(installed_catalog_ids(rows).is_empty());
            assert_blocked(&root, &mut st, key);
            add_questie(&root, &mut st);
            let rows = build_packages(&st, &catalog::bundled(), &wow::scan_addons(&root));
            assert_eq!(rows.len(), 2);
            assert_eq!(rows.iter().find(|p| p.key == QUESTIE).unwrap().folders, ["Questie"]);
            assert_blocked(&root, &mut st, key);
            fs::remove_dir_all(root).unwrap();
        }

        #[test]
        fn standalone_trace_with_its_own_curse_id_blocks_install_and_update() {
            check_standalone("curse", "## X-Curse-Project-ID: 1695789\n", "curse:1695789");
        }

        #[test]
        fn standalone_trace_without_source_ids_blocks_install_and_update() {
            check_standalone("no-id", "", "folder:QuestieTrace");
        }

        #[test]
        fn trace_alone_cannot_resurrect_questie_from_a_record_or_fingerprint() {
            let root = fixture("leftover", "## X-Website: https://github.com/Questie/Questie\n");
            let mut st = AppState::default();
            st.installed.insert(QUESTIE.into(), Installed {
                source: "github".into(), source_id: "Questie/Questie".into(),
                folders: vec!["Questie".into(), "QuestieTrace".into()], ..Default::default()
            });
            let mut folders = wow::scan_addons(&root);
            apply_matches(&mut folders, |_| Some(FolderMatch { mod_id: 334372, file_name: "Questie.zip".into() }));
            let rows = build_packages(&st, &catalog::bundled(), &folders);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].name, "QuestieTrace");
            assert_eq!(rows[0].key, "folder:QuestieTrace");
            assert!(rows[0].source.is_none() && rows[0].curse_id.is_none());
            assert!(installed_catalog_ids(rows).is_empty());
            fs::remove_dir_all(root).unwrap();
        }

        fn missing_primary(case: &str) -> (PathBuf, AppState) {
            let root = fixture(case, "");
            let mut st = retired_pair(&root);
            install_bundle(&root, &mut st).unwrap();
            fs::remove_dir_all(root.join("Interface/AddOns/Questie")).unwrap();
            (root, st)
        }

        fn check_replaced_trace(case: &str, extra: &str, owner: &str) {
            let (root, mut st) = missing_primary(case);
            let addons = root.join("Interface/AddOns");
            st.save_to(&root).unwrap();
            // An external uninstall leaves the old record intact. A new folder
            // at the same path is not the original bundle's detached Trace.
            fs::remove_dir_all(addons.join("QuestieDB")).unwrap();
            fs::remove_dir_all(addons.join("QuestieTrace")).unwrap();
            fixture(case, extra);
            st = AppState::load_from(&root);
            let before = serde_json::to_value(&st).unwrap();
            let error = install_bundle(&root, &mut st).unwrap_err().to_string();
            assert_eq!(error, format!("cannot replace addon folder QuestieTrace: it belongs to {owner}"));
            assert!(!addons.join("Questie").exists());
            assert!(!addons.join("QuestieDB").exists());
            assert_eq!(serde_json::to_value(&st).unwrap(), before);
            assert_eq!(fs::read_to_string(addons.join("QuestieTrace/local.lua")).unwrap(), "keep this file");

            // Manually restoring just the primary must not adopt Trace either.
            add_questie(&root, &mut AppState::default());
            let rows = build_packages(&st, &catalog::bundled(), &wow::scan_addons(&root));
            assert_eq!(rows.iter().find(|p| p.key == QUESTIE).unwrap().folders, ["Questie"]);
            assert_blocked(&root, &mut st, owner);
            fs::remove_dir_all(root).unwrap();
        }

        #[test]
        fn external_removal_then_idless_trace_blocks_reinstall() {
            check_replaced_trace("replaced-idless", "", "folder:QuestieTrace");
        }

        #[test]
        fn external_removal_then_curse_trace_blocks_reinstall() {
            check_replaced_trace("replaced-curse", "## X-Curse-Project-ID: 1695789\n", "curse:1695789");
        }

        #[test]
        fn recorded_components_without_questie_are_recyclable_and_allow_reinstall() {
            for (case, remaining) in [
                ("both-left", &["QuestieDB", "QuestieTrace"][..]),
                ("db-left", &["QuestieDB"][..]),
                ("trace-left", &["QuestieTrace"][..]),
            ] {
                let (root, mut st) = missing_primary(case);
                let addons = root.join("Interface/AddOns");
                // The bundle ships these TOCs: files changed after placement would
                // make QuestieTrace a separate addon.
                install_bundle_with(&root, &mut st, |_| "## Title: Questie\n## X-Wago-ID: qv634BKb\n\
                    ## X-Website: https://github.com/Questie/Questie".into()).unwrap();
                fs::remove_dir_all(addons.join("Questie")).unwrap();
                for name in ["QuestieDB", "QuestieTrace"] {
                    if !remaining.contains(&name) {
                        fs::remove_dir_all(addons.join(name)).unwrap();
                    }
                }
                let mut folders = wow::scan_addons(&root);
                apply_matches(&mut folders, |_| Some(FolderMatch { mod_id: 334372, file_name: "Questie.zip".into() }));
                let rows = build_packages(&st, &catalog::bundled(), &folders);
                assert_eq!(rows.len(), remaining.len());
                for (p, name) in rows.iter().zip(remaining) {
                    assert_eq!(p.key, format!("folder:{name}"));
                    assert_eq!(p.name, *name);
                    assert!(!p.managed && p.catalog_id.is_none() && p.source.is_none() && p.curse_id.is_none());
                    check_recycle_ownership(&st, &rows, p).unwrap();
                }
                install_bundle(&root, &mut st).unwrap();
                let rows = build_packages(&st, &catalog::bundled(), &wow::scan_addons(&root));
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].key, QUESTIE);
                assert_eq!(rows[0].folders, ["Questie", "QuestieDB", "QuestieTrace"]);
                fs::remove_dir_all(root).unwrap();
            }
        }

        #[test]
        fn held_trace_remnant_and_new_standalone_trace_cannot_be_overwritten() {
            let (root, mut st) = missing_primary("recycled");
            let addons = root.join("Interface/AddOns");
            fs::remove_dir_all(addons.join("QuestieDB")).unwrap();
            let trace = addons.join("QuestieTrace");
            fs::write(trace.join("local.lua"), "keep this file").unwrap();
            let rows = build_packages(&st, &catalog::bundled(), &wow::scan_addons(&root));
            let p = &rows[0];
            assert_eq!(p.key, "folder:QuestieTrace");
            let verify_hold = |st: &mut AppState| {
                let error = install_bundle(&root, st).unwrap_err().to_string();
                assert!(error.contains("it belongs to folder:QuestieTrace"), "{error}");
                assert_eq!(fs::read_to_string(trace.join("local.lua")).unwrap(), "keep this file");
            };
            for key in [p.key.as_str(), QUESTIE] {
                st.pinned.insert(key.into());
                verify_hold(&mut st);
                st.pinned.remove(key);
                st.ignored.insert(key.into());
                verify_hold(&mut st);
                st.ignored.remove(key);
            }
            check_recycle_ownership(&st, &rows, p).unwrap();
            // Stand in for the OS Recycle Bin with a move inside the fixture.
            fs::rename(&trace, root.join("recycled")).unwrap();
            forget_removed_components(&mut st, &p.folders);
            assert!(!st.installed[QUESTIE].folders.contains(&"QuestieTrace".to_string()));
            fs::create_dir(&trace).unwrap();
            fs::write(trace.join("QuestieTrace.toc"), TRACE_TOC).unwrap();
            fs::write(trace.join("local.lua"), "standalone").unwrap();
            let error = install_bundle(&root, &mut st).unwrap_err().to_string();
            assert!(error.contains("it belongs to folder:QuestieTrace"));
            assert_eq!(fs::read_to_string(trace.join("local.lua")).unwrap(), "standalone");
            fs::remove_dir_all(root).unwrap();
        }

        /// Upgrades from the released build 48, and the copies of Questie's extra
        /// folders that can turn up beside a recorded bundle.
        mod upgrades {
            use super::*;
            use serde_json::json;

            const BUNDLE_VERSION: &str = "Questie-v12.23.1+v1.1.20";
            const TRACE_CURSE: &str = "## X-Curse-Project-ID: 1695789\n";

            fn game(case: &str) -> PathBuf {
                let root = std::env::temp_dir().join(format!("af-b48-{case}-{}", std::process::id()));
                let _ = fs::remove_dir_all(&root);
                fs::create_dir_all(root.join("Interface/AddOns")).unwrap();
                root
            }

            fn addon(root: &Path, name: &str, version: &str, extra: &str) -> PathBuf {
                let dir = root.join("Interface/AddOns").join(name);
                fs::create_dir_all(&dir).unwrap();
                fs::write(dir.join(format!("{name}.toc")), format!("## Title: {name}\n## Version: {version}\n{extra}")).unwrap();
                fs::write(dir.join("core.lua"), format!("-- {name} {version}")).unwrap();
                dir
            }

            fn bundle(root: &Path) {
                addon(root, "Questie", "12.23.1", "## X-Curse-Project-ID: 334372\n## RequiredDeps: QuestieDB\n");
                addon(root, "QuestieDB", "1.1.20", "");
                addon(root, "QuestieTrace", "1.18.0", "");
            }

            fn record(source: &str, id: &str, version: &str, folders: &[&str], at: u64) -> serde_json::Value {
                json!({ "source": source, "source_id": id, "version": version, "folders": folders, "installed_at": at })
            }

            fn bundle_record(at: u64) -> serde_json::Value {
                json!({ QUESTIE: record("github", "Questie/Questie", BUNDLE_VERSION, &["Questie", "QuestieDB", "QuestieTrace"], at) })
            }

            /// Exactly the fields build 48 wrote, then this build's own save and a restart.
            fn upgrade(root: &Path, installed: serde_json::Value, pinned: &[&str], ignored: &[&str]) -> AppState {
                let settings = root.join("settings");
                fs::create_dir_all(&settings).unwrap();
                fs::write(settings.join("state.json"), serde_json::to_vec_pretty(&json!({
                    "install_path": root, "wago_key": null, "installed": installed,
                    "allow_prerelease": false, "pinned": pinned, "ignored": ignored,
                    "skip_self_update": null, "last_seen_build": 48, "auto_update": false,
                    "dismissed_live_hint": null, "skip_auto_backup": false, "last_auto_backup": 0
                })).unwrap()).unwrap();
                AppState::load_from(&settings).save_to(&settings).unwrap();
                restart(&AppState::load_from(&settings), root)
            }

            fn restart(st: &AppState, root: &Path) -> AppState {
                let settings = root.join("settings");
                st.clone().save_to(&settings).unwrap();
                AppState::load_from(&settings)
            }

            fn rows(st: &AppState) -> Vec<Package> {
                let install = st.install_path.as_deref().unwrap();
                build_packages(st, &catalog::bundled(), &scan_with_matches(install, st.held_questie_db()))
            }

            fn row(st: &AppState, key: &str) -> Package {
                let all = rows(st);
                all.iter().find(|p| p.key == key).cloned().unwrap_or_else(|| {
                    panic!("no {key} in {:?}", all.iter().map(|p| (&p.key, &p.folders)).collect::<Vec<_>>())
                })
            }

            fn place(root: &Path, st: &AppState, key: &str, src: &Source, folders: &[&str]) -> anyhow::Result<install::Placed> {
                let zip = root.join("other.zip");
                write_zip(&zip, folders);
                let _lock = install::lock_addons(&root.join("Interface/AddOns"))?;
                place_package_locked(&zip, root.to_str().unwrap(), st, &catalog::bundled(), key, src)
            }

            fn write_zip(zip: &Path, folders: &[&str]) {
                let mut archive = zip::ZipWriter::new(fs::File::create(zip).unwrap());
                for name in folders {
                    archive.start_file(format!("{name}/{name}.toc"), zip::write::SimpleFileOptions::default()).unwrap();
                    writeln!(archive, "## Title: {name}\n## Version: 3").unwrap();
                }
                archive.finish().unwrap();
            }

            fn refused(result: anyhow::Result<impl std::fmt::Debug>, folder: &str, owner: &str) {
                assert_eq!(result.unwrap_err().to_string(), format!("cannot replace addon folder {folder}: it belongs to {owner}"));
            }

            fn check_ordinary_upgrade(case: &str, untouched: bool) {
                let root = game(case);
                addon(&root, "Plater", "v600", "");
                let demo = addon(&root, "MyDemo", "1.4", "");
                if !untouched {
                    // Changed since the install, or a different game than it was for.
                    addon(&root, "Plater", "v600", "## Notes: edited\n");
                }
                let at = if untouched { state::now_secs() } else { state::now_secs() - 86_400 };
                let mut st = upgrade(&root, json!({
                    "cat:plater": record("curse", "100547", "Plater-v600", &["Plater"], at),
                    "github:someone/MyDemo": record("github", "someone/MyDemo", "1.4", &["MyDemo"], at),
                }), &["github:someone/MyDemo"], &[]);
                for _ in 0..2 {
                    let plater = row(&st, "cat:plater");
                    assert_eq!(plater.source, Some(Source::Curse(100547)), "the chosen source is kept");
                    assert_eq!(plater.installed_version.as_deref(), Some("Plater-v600"));
                    let mine = row(&st, "github:someone/MyDemo");
                    assert_eq!(mine.source, Some(Source::Github("someone/MyDemo".into())), "the updater is kept");
                    assert!(mine.pinned);
                    // Only files that are still what was installed may be deleted outright.
                    for p in [&plater, &mine] {
                        assert_eq!(p.managed, untouched);
                        assert_eq!(owned_folders(&st, p).is_empty(), !untouched);
                    }
                    assert_eq!(key_for_source(&catalog::bundled(), &st, &Source::Github("Someone/mydemo".into()), None), "github:someone/MyDemo");
                    let other = Source::Github("else/Pack".into());
                    refused(place(&root, &st, "github:else/Pack", &other, &["MyDemo"]), "MyDemo", "github:someone/MyDemo");
                    assert_eq!(fs::read_to_string(demo.join("core.lua")).unwrap(), "-- MyDemo 1.4");
                    st = restart(&st, &root);
                }
                // An older build finds its whole list again.
                let saved: serde_json::Value = serde_json::from_slice(&fs::read(root.join("settings/state.json")).unwrap()).unwrap();
                assert_eq!(saved["installed"].as_object().unwrap().len(), 2);

                // The next update makes it an ordinary record, and leaves the other alone.
                let src = Source::Curse(100547);
                let placed = place(&root, &st, "cat:plater", &src, &["Plater"]).unwrap();
                record_placement(&mut st, "cat:plater", &Installed { source: "curse".into(), source_id: "100547".into(),
                    version: "Plater-v601".into(), folders: placed.folders, installed_at: state::now_secs() }, None);
                let st = restart(&st, &root);
                assert!(row(&st, "cat:plater").managed);
                assert_eq!(row(&st, "cat:plater").installed_version.as_deref(), Some("Plater-v601"));
                assert!(row(&st, "github:someone/MyDemo").pinned);
                fs::remove_dir_all(root).unwrap();
            }

            #[test]
            fn an_untouched_b48_installation_stays_managed() {
                check_ordinary_upgrade("untouched", true);
            }

            #[test]
            fn a_changed_b48_installation_keeps_its_identity_but_not_the_right_to_delete() {
                check_ordinary_upgrade("changed", false);
            }

            #[test]
            fn b48_records_follow_to_another_game_without_authority_over_its_files() {
                let (first, second) = (game("shared-first"), game("shared-second"));
                addon(&first, "MyDemo", "1.4", "");
                addon(&second, "MyDemo", "1.2", "");
                let key = "github:someone/MyDemo";
                let mut st = upgrade(&first, json!({ key: record("github", "someone/MyDemo", "1.4", &["MyDemo"], state::now_secs()) }), &[key], &[]);
                // The copy in the other game is older than the record.
                let old = std::time::SystemTime::now() - std::time::Duration::from_secs(86_400);
                for file in ["MyDemo.toc", "core.lua"] {
                    fs::File::options().write(true).open(second.join("Interface/AddOns/MyDemo").join(file)).unwrap().set_modified(old).unwrap();
                }
                st.select_install(second.to_str().unwrap().into());
                let mut st = restart(&st, &first);
                let copy = row(&st, key);
                assert_eq!(copy.source, Some(Source::Github("someone/MyDemo".into())));
                assert_eq!(copy.installed_version.as_deref(), Some("1.2"), "the record's version is the other game's");
                assert!(copy.pinned && !copy.managed && owned_folders(&st, &copy).is_empty());
                st.select_install(first.to_str().unwrap().into());
                assert!(row(&restart(&st, &first), key).managed);
                for root in [first, second] { fs::remove_dir_all(root).unwrap(); }
            }

            #[test]
            fn a_b48_bundle_and_its_remnants_update_normally() {
                for (case, left) in [
                    ("complete", &["Questie", "QuestieDB", "QuestieTrace"][..]),
                    ("trace", &["QuestieTrace"][..]),
                    ("db", &["QuestieDB"][..]),
                    ("both", &["QuestieDB", "QuestieTrace"][..]),
                ] {
                    // With a wrong clock only the versions tie the folders to the record.
                    for wrong_clock in [false, true] {
                        let root = game(&format!("bundle-{case}-{wrong_clock}"));
                        bundle(&root);
                        for name in ["Questie", "QuestieDB", "QuestieTrace"].iter().filter(|n| !left.contains(n)) {
                            fs::remove_dir_all(root.join("Interface/AddOns").join(name)).unwrap();
                        }
                        let mut installed = bundle_record(state::now_secs());
                        if wrong_clock {
                            installed[QUESTIE]["installed_at"] = 0.into();
                            installed[QUESTIE]["version"] = "2".into();
                            for name in left { addon(&root, name, "2", ""); }
                        }
                        let mut st = upgrade(&root, installed, &[], &[]);
                        if case == "complete" {
                            assert_eq!(row(&st, QUESTIE).folders, left, "{case}");
                        }
                        install_bundle(&root, &mut st).unwrap_or_else(|e| panic!("{case} {wrong_clock}: {e}"));
                        let st = restart(&st, &root);
                        assert_eq!(rows(&st).len(), 1, "{case}");
                        assert_eq!(row(&st, QUESTIE).folders, ["Questie", "QuestieDB", "QuestieTrace"]);
                        fs::remove_dir_all(root).unwrap();
                    }
                }
            }

            #[test]
            fn a_separate_trace_beside_a_b48_bundle_is_not_adopted() {
                for (case, extra, owner) in [("plain", "", "folder:QuestieTrace"), ("curse", TRACE_CURSE, "curse:1695789")] {
                    let root = game(&format!("beside-{case}"));
                    bundle(&root);
                    let trace = addon(&root, "QuestieTrace", "1.18.0", extra);
                    fs::write(trace.join("local.lua"), "keep this file").unwrap();
                    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
                    fs::File::options().write(true).open(trace.join("local.lua")).unwrap().set_modified(later).unwrap();
                    let mut st = upgrade(&root, bundle_record(state::now_secs()), &[], &[]);
                    assert!(!row(&st, QUESTIE).folders.contains(&"QuestieTrace".to_string()));
                    refused(install_bundle(&root, &mut st), "QuestieTrace", owner);
                    assert_eq!(fs::read_to_string(trace.join("local.lua")).unwrap(), "keep this file");
                    // The way out: move the separate copy to the Recycle Bin.
                    let all = rows(&st);
                    check_recycle_ownership(&st, &all, all.iter().find(|p| p.key == owner).unwrap()).unwrap();
                    fs::remove_dir_all(root).unwrap();
                }
            }

            #[test]
            fn held_databases_are_protected_without_a_fingerprint() {
                for (case, pinned, ignored, owner) in [
                    ("pinned", &["curse:555"][..], &[][..], "curse:555"),
                    ("ignored", &[][..], &["curse:555"][..], "curse:555"),
                    ("github", &["github:someone/QuestieDB"][..], &[][..], "github:someone/QuestieDB"),
                    ("folder", &["folder:QuestieDB"][..], &[][..], "folder:QuestieDB"),
                ] {
                    let root = game(&format!("db-{case}"));
                    addon(&root, "Questie", "1", "## RequiredDeps: QuestieDB\n");
                    let db = addon(&root, "QuestieDB", "1", "");
                    fs::write(db.join("local.lua"), "keep this file").unwrap();
                    let installed = if case == "github" {
                        json!({ owner: record("github", "someone/QuestieDB", "1", &["QuestieDB"], state::now_secs() - 86_400) })
                    } else {
                        json!({})
                    };
                    let mut st = upgrade(&root, installed, pinned, ignored);
                    let held = row(&st, owner);
                    assert_eq!(held.folders, ["QuestieDB"]);
                    assert_eq!((held.pinned, held.ignored), (!pinned.is_empty(), !ignored.is_empty()));
                    refused(install_bundle(&root, &mut st), "QuestieDB", owner);
                    assert_eq!(fs::read_to_string(db.join("local.lua")).unwrap(), "keep this file");
                    if case != "github" {
                        st.pinned.clear();
                        st.ignored.clear();
                        install_bundle(&root, &mut restart(&st, &root)).unwrap();
                    }
                    fs::remove_dir_all(root).unwrap();
                }
            }

            #[test]
            fn a_database_pinned_after_the_fingerprints_are_gone_is_protected() {
                let root = game("db-cold-pin");
                addon(&root, "Questie", "1", "");
                let db = addon(&root, "QuestieDB", "1", "");
                let mut st = AppState::default();
                st.select_install(root.to_str().unwrap().into());
                // As the CLI does it: `check` and `pin` are separate processes.
                let mut st = restart(&st, &root);
                st.pinned.insert("curse:555".into());
                let mut st = restart(&st, &root);
                refused(install_bundle(&root, &mut st), "QuestieDB", "curse:555");
                assert!(db.join("core.lua").exists());
                fs::remove_dir_all(root).unwrap();
            }

            #[test]
            fn a_hold_on_another_curseforge_addon_does_not_block_questie() {
                let root = game("db-other-hold");
                addon(&root, "Questie", "1", "");
                addon(&root, "QuestieDB", "1", "");
                addon(&root, "Bagnon", "1", "## X-Curse-Project-ID: 777\n");
                let mut st = upgrade(&root, json!({}), &["curse:777"], &[]);
                assert_eq!(row(&st, QUESTIE).folders, ["Questie", "QuestieDB"]);
                install_bundle(&root, &mut st).unwrap();
                fs::remove_dir_all(root).unwrap();
            }

            fn check_trace_unpacked_over_a_bundle(case: &str, extra: &str, owner: &str) {
                for primary in [true, false] {
                    let root = game(&format!("over-{case}-{primary}"));
                    let mut st = AppState::default();
                    st.select_install(root.to_str().unwrap().into());
                    install_bundle(&root, &mut st).unwrap();
                    let trace = addon(&root, "QuestieTrace", "2", extra);
                    fs::write(trace.join("local.lua"), "keep this file").unwrap();
                    if !primary {
                        fs::remove_dir_all(root.join("Interface/AddOns/Questie")).unwrap();
                    }
                    let mut st = restart(&st, &root);
                    if primary {
                        assert!(!owned_folders(&st, &row(&st, QUESTIE)).contains(&"QuestieTrace".to_string()));
                    }
                    assert_eq!(row(&st, owner).folders, ["QuestieTrace"]);
                    refused(install_bundle(&root, &mut st), "QuestieTrace", owner);
                    assert_eq!(fs::read_to_string(trace.join("local.lua")).unwrap(), "keep this file");
                    // It can still be removed on purpose, and then Questie updates.
                    let all = rows(&st);
                    check_recycle_ownership(&st, &all, all.iter().find(|p| p.key == owner).unwrap()).unwrap();
                    fs::rename(&trace, root.join("recycled")).unwrap();
                    forget_removed_components(&mut st, &["QuestieTrace".into()]);
                    install_bundle(&root, &mut st).unwrap();
                    fs::remove_dir_all(root).unwrap();
                }
            }

            #[test]
            fn an_idless_trace_unpacked_over_the_bundled_one_is_kept() {
                check_trace_unpacked_over_a_bundle("plain", "", "folder:QuestieTrace");
            }

            #[test]
            fn a_curseforge_trace_unpacked_over_the_bundled_one_is_kept() {
                check_trace_unpacked_over_a_bundle("curse", TRACE_CURSE, "curse:1695789");
            }

            fn local_zip(root: &Path, st: &mut AppState, folders: &[&str]) {
                let (zip, addons) = (root.join("local.zip"), root.join("Interface/AddOns"));
                write_zip(&zip, folders);
                let plan = install::local_zip(&zip, &addons, None).unwrap();
                let _lock = install::lock_addons(&addons).unwrap();
                let placed = install::install_local_zip_locked(&zip, &addons, &plan).unwrap();
                record_local_zip(st, &placed, &wow::scan_addons(root));
            }

            #[test]
            fn a_local_bundle_zip_still_updates_from_the_catalogue() {
                for recorded in [true, false] {
                    let root = game(&format!("zip-bundle-{recorded}"));
                    let mut st = AppState::default();
                    st.select_install(root.to_str().unwrap().into());
                    if recorded {
                        install_bundle(&root, &mut st).unwrap();
                    }
                    local_zip(&root, &mut st, &["Questie", "QuestieDB", "QuestieTrace"]);
                    let mut st = restart(&st, &root);
                    let questie = row(&st, QUESTIE);
                    assert_eq!(questie.folders, ["Questie", "QuestieDB", "QuestieTrace"]);
                    assert_eq!(questie.installed_version.as_deref(), Some("3"));
                    assert_eq!(questie.managed, recorded);
                    install_bundle(&root, &mut st).unwrap();
                    fs::remove_dir_all(root).unwrap();
                }
            }

            #[test]
            fn a_local_trace_zip_is_separate_and_removable() {
                let root = game("zip-trace");
                let mut st = AppState::default();
                st.select_install(root.to_str().unwrap().into());
                install_bundle(&root, &mut st).unwrap();
                local_zip(&root, &mut st, &["QuestieTrace"]);
                let mut st = restart(&st, &root);
                assert_eq!(row(&st, QUESTIE).installed_version.as_deref(), Some("2"), "not QuestieTrace's version");
                refused(install_bundle(&root, &mut st), "QuestieTrace", "folder:QuestieTrace");
                let all = rows(&st);
                check_recycle_ownership(&st, &all, all.iter().find(|p| p.key == "folder:QuestieTrace").unwrap()).unwrap();
                fs::remove_dir_all(root).unwrap();
            }

            #[test]
            fn retired_trace_holds_stay_on_the_trace_after_an_upgrade() {
                for (pin, extra, at) in [(true, "", None), (false, TRACE_CURSE, None), (true, TRACE_CURSE, Some(86_400)), (false, "", Some(0))] {
                    let root = game(&format!("retired-hold-{pin}-{}", at.is_some()));
                    addon(&root, "Questie", "1", "");
                    let trace = addon(&root, "QuestieTrace", "1.18.0", extra);
                    // Build 48 gave a Trace installed by hand the catalogue's key too.
                    let installed = match at {
                        Some(age) => json!({ RETIRED: record("github", "Questie/QuestieTrace", "1.18.0", &["QuestieTrace"], state::now_secs() - age) }),
                        None => json!({}),
                    };
                    let (pinned, ignored) = if pin { (&[RETIRED][..], &[][..]) } else { (&[][..], &[RETIRED][..]) };
                    let mut st = upgrade(&root, installed, pinned, ignored);
                    let held = row(&st, RETIRED);
                    assert_eq!((held.pinned, held.ignored), (pin, !pin));
                    assert_eq!(held.folders, ["QuestieTrace"]);
                    refused(install_bundle(&root, &mut st), "QuestieTrace", &format!("{RETIRED} ({})", if pin { "pinned" } else { "ignored" }));
                    assert!(trace.join("core.lua").exists());
                    fs::remove_dir_all(root).unwrap();
                }
            }

            #[test]
            fn unrelated_packages_cannot_replace_a_trace_they_do_not_own() {
                let root = game("unrelated");
                let trace = addon(&root, "QuestieTrace", "1.18.0", "");
                fs::write(trace.join("local.lua"), "keep this file").unwrap();
                let old = state::now_secs() - 86_400;
                let st = upgrade(&root, json!({ RETIRED: record("github", "Questie/QuestieTrace", "1", &["QuestieTrace"], old) }), &[], &[]);
                let pack = Source::Github("else/Pack".into());
                refused(place(&root, &st, "github:else/Pack", &pack, &["Pack", "QuestieTrace"]), "QuestieTrace", "folder:QuestieTrace");
                assert_eq!(fs::read_to_string(trace.join("local.lua")).unwrap(), "keep this file");
                assert!(!root.join("Interface/AddOns/Pack").exists());
                // Asking for QuestieTrace itself still installs it, unless it is held.
                let own = Source::Github("Questie/QuestieTrace".into());
                let key = key_for_source(&catalog::bundled(), &st, &own, None);
                let mut held = st.clone();
                held.pinned.insert("folder:QuestieTrace".into());
                refused(place(&root, &held, &key, &own, &["QuestieTrace"]), "QuestieTrace", "folder:QuestieTrace");
                place(&root, &st, &key, &own, &["QuestieTrace"]).unwrap();
                fs::remove_dir_all(root).unwrap();
            }

            #[test]
            fn a_link_inside_the_bundled_trace_does_not_make_it_separate() {
                // ForeverSVFix links SavedVariables, which change all the time, into addons.
                let root = game("linked");
                let mut st = AppState::default();
                st.select_install(root.to_str().unwrap().into());
                install_bundle(&root, &mut st).unwrap();
                let saved = root.join("SavedVariables");
                fs::create_dir_all(&saved).unwrap();
                fs::write(saved.join("QuestieTrace.lua"), "data").unwrap();
                let link = root.join("Interface/AddOns/QuestieTrace/ForeverSVFixData");
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    let native = |p: &Path| p.to_string_lossy().replace('/', "\\");
                    let made = std::process::Command::new("cmd").creation_flags(0x08000000)
                        .args(["/c", "mklink", "/J", &native(&link), &native(&saved)]).output().unwrap();
                    assert!(made.status.success(), "mklink failed: {}", String::from_utf8_lossy(&made.stderr));
                }
                #[cfg(not(windows))]
                std::os::unix::fs::symlink(&saved, &link).unwrap();
                assert_eq!(row(&st, QUESTIE).folders, ["Questie", "QuestieDB", "QuestieTrace"]);
                install_bundle(&root, &mut st).unwrap();
                assert_eq!(fs::read_to_string(saved.join("QuestieTrace.lua")).unwrap(), "data");
                fs::remove_dir_all(root).unwrap();
            }
        }
    }

    #[test]
    fn plugins_with_their_own_wago_id_join_their_parent() {
        let catalog: Catalog = serde_json::from_str(r#"{"addons":[
            {"id":"details","name":"Details!","folders":["Details"],"curse":61284}
        ]}"#).unwrap();
        let mut details = folder("Details", &[], None);
        details.curse = Some(61284);
        let mut streamer = folder("Details_Streamer", &["Details"], None);
        streamer.wago = Some("VBNB9MGx".into());
        let mut other = folder("Plater", &["Details"], None);
        other.wago = Some("plater-id".into());
        let folders = vec![details, folder("Details_DataStorage", &["Details"], None), streamer, other];
        let pkgs = build_packages(&AppState::default(), &catalog, &folders);
        assert_eq!(pkgs.len(), 2);
        let d = pkgs.iter().find(|p| p.key == "cat:details").unwrap();
        assert_eq!(d.folders, vec!["Details", "Details_DataStorage", "Details_Streamer"]);
        // A Wago-tagged addon that merely depends on Details stays its own row.
        assert!(pkgs.iter().any(|p| p.key == "wago:plater-id" && p.folders == vec!["Plater"]));
    }

    #[test]
    fn group_requires_an_installed_required_parent() {
        let folders = vec![
            folder("EllesmereUI", &[], None),
            folder("LibStub", &[], None),
            // A group alone does not establish folder ownership.
            grouped_folder("EllesmereUIExtra", &[], "EllesmereUI"),
            // A required dependency alone can be an independent addon/library.
            folder("EllesmereUIPlugin", &["EllesmereUI"], None),
            grouped_folder("OtherAddon", &["LibStub"], "EllesmereUI"),
            // Shared category labels and missing parents are not packages.
            grouped_folder("FirstTool", &["LibStub"], "Tools"),
            grouped_folder("SecondTool", &["LibStub"], "Tools"),
            grouped_folder("OrphanModule", &["MissingCore"], "MissingCore"),
        ];
        let pkgs = build_packages(&AppState::default(), &Catalog::default(), &folders);
        assert_eq!(pkgs.len(), folders.len());
        for f in &folders {
            let pkg = pkgs.iter().find(|p| p.key == format!("folder:{}", f.folder)).unwrap();
            assert_eq!(pkg.folders, vec![f.folder.clone()]);
        }
        let orphan = pkgs.iter().find(|p| p.name == "OrphanModule").unwrap();
        assert_eq!(orphan.missing_deps.len(), 1);
        assert_eq!(orphan.missing_deps[0].folder, "MissingCore");
    }

    #[test]
    fn group_preserves_explicit_package_ownership() {
        let mut st = AppState::default();
        st.installed.insert(
            "github:author/Plugin".into(),
            Installed {
                source: "github".into(), source_id: "author/Plugin".into(), version: "2.0".into(),
                folders: vec!["ManagedPlugin".into()], installed_at: 0,
            },
        );
        let cat: Catalog = serde_json::from_str(r#"{"addons":[
            {"id":"dbm","name":"Deadly Boss Mods","folders":["DBM-Core"]},
            {"id":"dbm-dungeons","name":"DBM Dungeons","folders":["DBM-Party-Forever"]}
        ]}"#).unwrap();
        let mut wago = grouped_folder("WagoPlugin", &["DBM-Core"], "DBM-Core");
        wago.wago = Some("another-project".into());
        let mut curse = grouped_folder("CursePlugin", &["DBM-Core"], "DBM-Core");
        curse.curse = Some(12345);
        let mut wowi = grouped_folder("WowiPlugin", &["DBM-Core"], "DBM-Core");
        wowi.wowi = Some(67890);
        let folders = vec![
            folder("DBM-Core", &[], None),
            grouped_folder("DBM-Party-Forever", &["DBM-Core"], "DBM-Core"),
            grouped_folder("ManagedPlugin", &["DBM-Core"], "DBM-Core"),
            wago, curse, wowi,
        ];
        let pkgs = build_packages(&st, &cat, &folders);
        assert_eq!(pkgs.len(), folders.len());
        for key in ["cat:dbm", "cat:dbm-dungeons", "github:author/Plugin",
            "wago:another-project", "curse:12345", "wowi:67890"] {
            let pkg = pkgs.iter().find(|p| p.key == key).unwrap();
            assert_eq!(pkg.folders.len(), 1, "{key}");
        }
        let managed = pkgs.iter().find(|p| p.key == "github:author/Plugin").unwrap();
        assert!(managed.managed);
        assert_eq!(managed.source, Some(Source::Github("author/Plugin".into())));
    }

    #[test]
    fn group_stops_at_an_identified_parent() {
        let mut st = AppState::default();
        st.installed.insert(
            // Updating an originally standalone addon retains its folder key.
            "folder:ManagedAddon".into(),
            Installed {
                source: "github".into(), source_id: "author/Managed".into(), version: "1.0".into(),
                folders: vec!["ManagedAddon".into()], installed_at: 0,
            },
        );
        let cat: Catalog = serde_json::from_str(r#"{"addons":[
            {"id":"catalogue-addon","name":"Catalogue addon","folders":["CatalogueAddon"]}
        ]}"#).unwrap();
        let mut project = grouped_folder("ProjectAddon", &["SharedFramework"], "SharedFramework");
        project.wago = Some("project-id".into());
        let folders = vec![
            folder("SharedFramework", &[], None),
            grouped_folder("CatalogueAddon", &["SharedFramework"], "SharedFramework"),
            grouped_folder("CatalogueOptions", &["CatalogueAddon"], "CatalogueAddon"),
            grouped_folder("ManagedAddon", &["SharedFramework"], "SharedFramework"),
            grouped_folder("ManagedOptions", &["ManagedAddon"], "ManagedAddon"),
            project,
            grouped_folder("ProjectOptions", &["ProjectAddon"], "ProjectAddon"),
        ];
        let pkgs = build_packages(&st, &cat, &folders);
        assert_eq!(pkgs.len(), 4);
        let framework = pkgs.iter().find(|p| p.key == "folder:SharedFramework").unwrap();
        assert_eq!(framework.folders, vec!["SharedFramework"]);
        for (key, parent, child) in [
            ("cat:catalogue-addon", "CatalogueAddon", "CatalogueOptions"),
            ("folder:ManagedAddon", "ManagedAddon", "ManagedOptions"),
            ("wago:project-id", "ProjectAddon", "ProjectOptions"),
        ] {
            let pkg = pkgs.iter().find(|p| p.key == key).unwrap();
            assert_eq!(pkg.folders, vec![parent, child], "{key}");
        }
        let managed = pkgs.iter().find(|p| p.key == "folder:ManagedAddon").unwrap();
        assert!(managed.managed);
        assert_eq!(managed.source, Some(Source::Github("author/Managed".into())));
        assert_eq!(managed.installed_version.as_deref(), Some("1.0"));
    }

    #[test]
    fn modules_group_under_their_core_without_catalogue() {
        let st = AppState::default();
        let cat = Catalog::default();
        let folders = vec![
            folder("DBM-Core", &[], None),
            folder("DBM-GUI", &["DBM-Core"], None),
            folder("DBM-StatusBarTimers", &["DBM-Core"], None),
            folder("BigWigs", &[], None),
            folder("BigWigs_Core", &["BigWigs"], None),
            folder("BigWigs_Sporefall", &["BigWigs_Core"], None),
            folder("Plater", &[], None),
            folder("LibStub", &[], None),
            folder("SomeAddon", &["LibStub"], None),
            folder("ModuleX", &[], Some("Plater")),
        ];
        let pkgs = build_packages(&st, &cat, &folders);
        let names: Vec<(String, usize)> = pkgs.iter().map(|p| (p.name.clone(), p.folders.len())).collect();
        assert!(names.contains(&("DBM-Core".into(), 3)), "{names:?}");
        assert!(names.contains(&("BigWigs".into(), 3)), "{names:?}");
        assert!(names.contains(&("Plater".into(), 2)), "{names:?}");
        assert!(names.contains(&("LibStub".into(), 1)), "{names:?}");
        assert!(names.contains(&("SomeAddon".into(), 1)), "{names:?}");
        assert_eq!(pkgs.len(), 5);
    }

    #[test]
    fn managed_folders_stay_with_their_package() {
        let mut st = AppState::default();
        st.installed.insert(
            "cat:bigwigs".into(),
            Installed { source: "github".into(), source_id: "x".into(), version: "v1".into(), folders: vec!["BigWigs".into(), "BigWigs_Zone".into()], installed_at: 0 },
        );
        let cat: Catalog = serde_json::from_str(r#"{"addons":[{"id":"bigwigs","name":"BigWigs","github":"a/b","folders":["BigWigs"]}]}"#).unwrap();
        let folders = vec![folder("BigWigs", &[], None), folder("BigWigs_Zone", &[], None)];
        let pkgs = build_packages(&st, &cat, &folders);
        assert_eq!(pkgs.len(), 1);
        assert_eq!(pkgs[0].folders.len(), 2);
        assert_eq!(pkgs[0].installed_version.as_deref(), Some("v1"));
        assert!(pkgs[0].managed);
    }

    #[test]
    fn missing_dependencies_are_reported_and_matched_to_catalogue() {
        let st = AppState::default();
        let cat: Catalog = serde_json::from_str(r#"{"addons":[{"id":"titan","name":"Titan Panel","github":"a/b","folders":["Titan"]}]}"#).unwrap();
        let folders = vec![
            folder("TitanReputation", &["Titan", "Blizzard_Foo", "!BugGrabber"], None),
            folder("BugSack", &["!BugGrabber"], None),
        ];
        let pkgs = build_packages(&st, &cat, &folders);
        let tr = pkgs.iter().find(|p| p.name == "TitanReputation").unwrap();
        let deps: Vec<&str> = tr.missing_deps.iter().map(|d| d.folder.as_str()).collect();
        assert_eq!(deps, vec!["Titan", "!BugGrabber"]);
        assert_eq!(tr.missing_deps[0].catalog_id.as_deref(), Some("titan"));
        assert!(tr.missing_deps[1].catalog_id.is_none());
    }

    fn scan_twitch(case: &str, extra_toc: &str) -> Vec<AddonFolder> {
        let root = std::env::temp_dir().join(format!("af-twitch-{case}-{}", std::process::id()));
        let dir = root.join("Interface").join("AddOns").join("TwitchEmotes");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("TwitchEmotes.toc"),
            format!("## Title: Twitch Emotes\n## Interface: 16001\n## Version: 1\n{extra_toc}")).unwrap();
        let folders = wow::scan_addons(&root);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(folders.len(), 1);
        folders
    }

    fn assert_twitch_link_only(state: &AppState, folders: &[AddonFolder]) {
        let packages = build_packages(state, &catalog::bundled(), folders);
        assert_eq!(packages.len(), 1);
        let p = &packages[0];
        assert_eq!(p.catalog_id.as_deref(), Some("twitch-emotes-forever"));
        assert_eq!(p.managed, !state.installed.is_empty());
        assert_eq!(p.source, None);
        assert_eq!(p.curse_id, None);
        assert_eq!(p.status, "link-only");
        assert_eq!(p.source_label, "GitHub");
        assert_eq!(p.source_url.as_deref(), Some("https://github.com/TheMizeGuy/WowForeverTwitchEmotes/releases/latest"));
        assert!(p.notice.as_deref().is_some_and(|n| n.contains("1.3 GB")));
        assert!(p.note.is_empty());
        assert!(!p.update_available);
    }

    #[test]
    fn twitch_emotes_stays_link_only_after_a_recorded_github_install() {
        let folders = scan_twitch("recorded", "");
        for key in ["cat:twitch-emotes-forever", "github:TheMizeGuy/WowForeverTwitchEmotes"] {
            let mut state = AppState::default();
            state.installed.insert(key.into(), Installed {
                source: "github".into(), source_id: "TheMizeGuy/WowForeverTwitchEmotes".into(),
                folders: vec!["TwitchEmotes".into()], ..Default::default()
            });
            assert_twitch_link_only(&state, &folders);
        }
    }

    #[test]
    fn twitch_emotes_stays_link_only_with_a_github_url_in_the_toc() {
        let mut folders = scan_twitch("toc", "## X-Website: https://github.com/TheMizeGuy/WowForeverTwitchEmotes\n");
        assert!(matches!(pick_source(None, &folders[0], None), Some(Source::Github(_))));
        assert_twitch_link_only(&AppState::default(), &folders);
        // A cached fingerprint must not change the link to CurseForge either.
        apply_matches(&mut folders, |_| Some(FolderMatch { mod_id: 7, file_name: "Twitch.zip".into() }));
        assert_twitch_link_only(&AppState::default(), &folders);
    }

    #[test]
    fn pasted_or_imported_twitch_repo_is_link_only_before_download() {
        let cat = catalog::bundled();
        let old = Source::Github("themizeguy/WowForeverTwitchEmotes".into());
        assert!(check_catalog_download(&cat, &old).unwrap_err().contains("1.3 GB"));
        assert!(check_catalog_download(&cat, &Source::Github("Questie/Questie".into())).is_ok());
        assert!(check_catalog_download(&cat, &Source::Github("author/custom".into())).is_ok());
    }

    #[test]
    fn managed_source_wins_and_github_key_is_used() {
        let mut st = AppState::default();
        st.installed.insert(
            "github:someone/Thing".into(),
            Installed { source: "github".into(), source_id: "someone/Thing".into(), version: "2.0".into(), folders: vec!["Thing".into()], installed_at: 0 },
        );
        let pkgs = build_packages(&st, &Catalog::default(), &[folder("Thing", &[], None)]);
        assert_eq!(pkgs[0].key, "github:someone/Thing");
        assert_eq!(pkgs[0].source, Some(Source::Github("someone/Thing".into())));
    }
}

#[cfg(test)]
mod redact_tests {
    use super::redact_paths;

    #[test]
    fn reports_do_not_show_a_windows_username() {
        let text = "Exe: C:\\Users\\SomeOne\\AppData\\Local\\AddonForge\\addonforge.exe\nInstall: C:/Users/SomeOne/Games/World of Warcraft";
        let out = redact_paths(text);
        assert!(!out.contains("SomeOne"), "{out}");
        assert!(out.contains("<user>"));
    }
}

#[cfg(test)]
mod moved_repo_tests {
    use super::*;

    fn entry() -> CatalogEntry {
        CatalogEntry {
            id: "easyfind".into(),
            name: "EasyFind".into(),
            github: Some("fallenguards/EasyFind".into()),
            github_moved_from: vec!["wowaddonmaker/EasyFind".into()],
            ..Default::default()
        }
    }

    fn saved(repo: &str) -> Installed {
        Installed { source: "github".into(), source_id: repo.into(), ..Default::default() }
    }

    #[test]
    fn a_saved_install_on_a_moved_repo_follows_the_catalogue() {
        let e = entry();
        let src = pick_source(Some(&e), &AddonFolder::default(), Some(&saved("wowaddonmaker/EasyFind")));
        assert!(matches!(src, Some(Source::Github(r)) if r == "fallenguards/EasyFind"));
        // The old name matches whatever its case.
        let src = pick_source(Some(&e), &AddonFolder::default(), Some(&saved("WowAddonMaker/easyfind")));
        assert!(matches!(src, Some(Source::Github(r)) if r == "fallenguards/EasyFind"));
    }

    #[test]
    fn a_saved_install_on_a_deleted_repo_stops_asking_github() {
        // MinimapButtonButton: the repo is gone and CurseForge opts out.
        let gone = CatalogEntry {
            id: "minimap-button-button".into(),
            name: "MinimapButtonButton".into(),
            curse: Some(446096),
            curse_locked: true,
            github_gone: vec!["syndenbock/MinimapButtonButton".into()],
            ..Default::default()
        };
        let src = pick_source(Some(&gone), &AddonFolder::default(), Some(&saved("Syndenbock/minimapbuttonbutton")));
        assert!(!matches!(src, Some(Source::Github(_))), "{src:?}");
        // With another source in the entry, that one is used.
        let wowi = CatalogEntry { wowi: Some(12345), ..gone.clone() };
        let src = pick_source(Some(&wowi), &AddonFolder::default(), Some(&saved("syndenbock/MinimapButtonButton")));
        assert!(matches!(src, Some(Source::Wowi(12345))), "{src:?}");
        // A different repo the user chose is untouched.
        let src = pick_source(Some(&gone), &AddonFolder::default(), Some(&saved("someone/MinimapButtonButton")));
        assert!(matches!(src, Some(Source::Github(r)) if r == "someone/MinimapButtonButton"));
    }

    #[test]
    fn a_repo_the_user_chose_is_still_kept() {
        let e = entry();
        // A fork the user installed from a link is not a moved name, so it stays.
        let src = pick_source(Some(&e), &AddonFolder::default(), Some(&saved("someone/EasyFind-fork")));
        assert!(matches!(src, Some(Source::Github(r)) if r == "someone/EasyFind-fork"));
    }
}
