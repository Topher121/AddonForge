//! Persistent local state: `%APPDATA%\AddonForge\state.json` (macOS: `~/Library/Application Support/AddonForge`).
//!
//! This is the only settings file the app writes outside the game's AddOns
//! folder (plus `addonforge.log` beside it). Written atomically (tmp +
//! rename) so a crash can never corrupt it.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Installed {
    /// Source kind: github | wago | wowi | tukui
    pub source: String,
    pub source_id: String,
    pub version: String,
    pub folders: Vec<String>,
    pub installed_at: u64,
}

impl Installed {
    pub fn claims(&self, folder: &str) -> bool {
        self.folders.iter().any(|f| f.eq_ignore_ascii_case(folder))
    }
}

/// Drop these folders from every record, and records left with none.
pub fn release_folders(records: &mut HashMap<String, Installed>, folders: &[String]) {
    records.retain(|_, rec| {
        let had_folders = !rec.folders.is_empty();
        rec.folders.retain(|f| !folders.iter().any(|gone| gone.eq_ignore_ascii_case(f)));
        !had_folders || !rec.folders.is_empty()
    });
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct AppState {
    /// Product folder we manage, e.g. `C:\...\World of Warcraft\_classic_beta_`.
    #[serde(default)]
    pub install_path: Option<String>,
    /// A Wago Addons API key from before build 25. Unused now (Wago's updater
    /// keys went Patreon-only and the source was dropped); kept so older
    /// state files still load.
    #[serde(default)]
    pub wago_key: Option<String>,
    /// Packages we installed in the selected game, keyed by package key.
    #[serde(default)]
    pub installed: HashMap<String, Installed>,
    /// Records from before each game had its own, whose files don't prove they
    /// belong to the selected game. They still name an addon, its source and its
    /// holds, and keep other packages off its folders, but never allow its files
    /// to be deleted outright. Saved among `installed`, flagged `unverified`.
    #[serde(skip)]
    pub unverified: HashMap<String, Installed>,
    #[serde(skip)]
    other_unverified: HashMap<PathBuf, HashMap<String, Installed>>,
    /// The records as an older build left them. It shared one list between all
    /// games, so each game starts from this the first time it is selected.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    legacy_installed: HashMap<String, Installed>,
    /// The game whose records are in `installed`, independent of the selection.
    #[serde(default)]
    installed_for: Option<String>,
    /// Ownership for the other game folders, restored only on selecting that path.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    other_installs: HashMap<PathBuf, HashMap<String, Installed>>,
    /// Per-game proof of which QuestieTrace directory came from our bundle.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub questie_trace_markers: HashMap<PathBuf, String>,
    /// Consider GitHub pre-releases and Wago beta builds when checking.
    #[serde(default)]
    pub allow_prerelease: bool,
    /// Package keys whose updates are held back.
    #[serde(default)]
    pub pinned: BTreeSet<String>,
    /// Package keys hidden from the Installed list.
    #[serde(default)]
    pub ignored: BTreeSet<String>,
    /// Which held package key belongs to QuestieDB in each game. This does
    /// not grant ownership or store the fingerprint or its file metadata.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    questie_db_holds: HashMap<PathBuf, String>,
    /// Held CurseForge keys seen on some other addon, so not QuestieDB's.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    other_curse_holds: BTreeSet<String>,
    /// A self-update version the user chose to skip ("v0.2.0-b7").
    #[serde(default)]
    pub skip_self_update: Option<String>,
    /// Build number of the last version that ran, for the one-time "what's new" note.
    #[serde(default)]
    pub last_seen_build: u32,
    /// Install every available update as soon as the launch check finishes
    /// (pinned and ignored addons are left alone).
    #[serde(default)]
    pub auto_update: bool,
    /// A live `_forever_` folder the user chose not to switch to from the beta
    /// folder, so the hint is not shown again for that path.
    #[serde(default)]
    pub dismissed_live_hint: Option<String>,
    /// The user switched OFF the automatic WTF backup before updates (stored
    /// negated so a fresh or older state file means "back up").
    #[serde(default)]
    pub skip_auto_backup: bool,
    /// When the last automatic WTF backup was made (seconds), so Update all
    /// makes one backup rather than one per addon.
    #[serde(default)]
    pub last_auto_backup: u64,
}


pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl AppState {
    pub fn select_install(&mut self, path: String) {
        self.switch_install(Some(path));
    }

    fn switch_install(&mut self, path: Option<String>) {
        let (installed, unverified) = (std::mem::take(&mut self.installed), std::mem::take(&mut self.unverified));
        if let Some(previous) = self.install_path.take().map(PathBuf::from) {
            // With older records about, an empty entry says this game has had its copy.
            if !installed.is_empty() || !self.legacy_installed.is_empty() {
                self.other_installs.insert(previous.clone(), installed);
            }
            if !unverified.is_empty() {
                self.other_unverified.insert(previous, unverified);
            }
        }
        if let Some(game) = path.as_deref().map(Path::new) {
            let (installed, unverified) = (self.other_installs.remove(game), self.other_unverified.remove(game));
            self.unverified = match (&installed, unverified) {
                (_, Some(records)) => records,
                (Some(_), None) => HashMap::new(),
                (None, None) => self.legacy_installed.clone(),
            };
            self.installed = installed.unwrap_or_default();
        }
        self.installed_for = path.clone();
        self.install_path = path;
        self.verify_records();
    }

    /// An unverified record becomes a normal one when every folder it names here
    /// still holds just what AddonForge wrote at the time it recorded.
    fn verify_records(&mut self) {
        let Some(addons) = self.install_path.as_deref().map(crate::addons_dir) else { return };
        let mut newest_first: Vec<_> = self.unverified.iter().map(|(k, r)| (Reverse(r.installed_at), k.clone())).collect();
        newest_first.sort();
        for (_, key) in newest_first {
            // An earlier pass can have taken every folder this one named.
            let Some(rec) = self.unverified.get(&key).filter(|_| !self.installed.contains_key(&key)) else { continue };
            let mut folders = Vec::new();
            let (mut proven, mut changed) = (false, false);
            for name in &rec.folders {
                let dir = addons.join(name);
                if fs::symlink_metadata(&dir).is_err() {
                    folders.push(name.clone());
                } else if rec.claims("Questie") && crate::questie_component(name) && !crate::bundle_placed(&addons, rec, name) {
                    // Another copy sits here now; the rest of the bundle can still be ours.
                } else if crate::install::unchanged_since(&dir, rec.installed_at) {
                    proven = true;
                    folders.push(name.clone());
                } else {
                    changed = true;
                    break;
                }
            }
            if proven && !changed {
                let mut rec = rec.clone();
                rec.folders = folders;
                release_folders(&mut self.unverified, &rec.folders);
                self.unverified.remove(&key);
                self.installed.insert(key, rec);
            }
        }
    }

    /// This game's record for a package, verified or not.
    pub fn record(&self, key: &str) -> Option<&Installed> {
        self.installed.get(key).or_else(|| self.unverified.get(key))
    }

    pub fn records(&self) -> impl Iterator<Item = (&String, &Installed)> {
        self.installed.iter().chain(&self.unverified)
    }

    pub fn records_mut(&mut self) -> impl Iterator<Item = &mut Installed> {
        self.installed.values_mut().chain(self.unverified.values_mut())
    }

    pub fn forget_record(&mut self, key: &str) {
        self.installed.remove(key);
        self.unverified.remove(key);
    }

    pub fn held(&self, key: &str) -> bool {
        self.pinned.contains(key) || self.ignored.contains(key)
    }

    /// Held CurseForge projects that nothing saved ties to a folder. A
    /// fingerprint match is only in memory, so after a restart any of these
    /// could be the hold on a separate QuestieDB.
    pub fn unplaced_curse_holds(&self) -> BTreeSet<u64> {
        let elsewhere = |key: &str| {
            let source = |r: &Installed| r.source == "curse" && key.strip_prefix("curse:") == Some(r.source_id.as_str());
            self.other_curse_holds.contains(key)
                || self.questie_db_holds.values().any(|k| k == key)
                || self.records().chain(&self.legacy_installed)
                    .chain(self.other_installs.values().chain(self.other_unverified.values()).flatten())
                    .any(|(k, r)| (k == key || source(r)) && !r.claims("QuestieDB"))
        };
        self.pinned.iter().chain(&self.ignored)
            .filter(|key| !elsewhere(key))
            .filter_map(|key| key.strip_prefix("curse:")?.parse().ok())
            .collect()
    }

    /// Returns whether any of these keys is a hold not yet known to be elsewhere.
    pub fn note_curse_holds(&mut self, keys: &[String]) -> bool {
        let new: Vec<_> = keys.iter()
            .filter(|k| k.starts_with("curse:") && self.held(k) && !self.other_curse_holds.contains(*k))
            .cloned().collect();
        self.other_curse_holds.extend(new.iter().cloned());
        !new.is_empty()
    }

    /// A different copy may have switched games while an archive was being
    /// placed. Commit the result to the original game without changing selection.
    pub fn change_install(&mut self, path: &str, change: impl FnOnce(&mut Self)) {
        if self.install_path.as_deref() == Some(path) {
            change(self);
            return;
        }
        let current = self.install_path.clone();
        self.select_install(path.to_string());
        change(self);
        self.switch_install(current);
    }

    /// `%APPDATA%\AddonForge`. `ADDONFORGE_STATE_DIR` overrides it so tests and
    /// screenshots can use a throwaway profile without touching the real one.
    pub fn dir() -> PathBuf {
        if let Some(dir) = std::env::var_os("ADDONFORGE_STATE_DIR").filter(|v| !v.is_empty()) {
            return PathBuf::from(dir);
        }
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("AddonForge")
    }

    pub fn path() -> PathBuf {
        Self::dir().join("state.json")
    }

    pub fn load() -> Self {
        Self::load_from(&Self::dir())
    }

    /// Current settings, else the last good copy, else empty.
    pub fn load_from(dir: &Path) -> Self {
        let read = |p: PathBuf| Self::from_saved(&fs::read(p).ok()?);
        let mut st = read(dir.join("state.json")).or_else(|| read(dir.join("state.json.bak"))).unwrap_or_default();
        // Older CLI selections could be relative to a different working directory.
        // Don't grant their records to whichever game happens to be here today.
        if !st.install_path.as_deref().is_some_and(|p| Path::new(p).is_absolute()) {
            st.install_path = None;
        }
        // Older selectors changed the path without changing the ownership map, so
        // its records are only taken as this game's own where the files bear it out.
        // A separate map for another game identifies settings already written
        // by the per-game selector before it recorded the active owner explicitly.
        let scoped = match &st.installed_for {
            Some(owner) => st.install_path.as_ref() == Some(owner),
            None => !st.other_installs.is_empty(),
        };
        if st.install_path.is_none() || !scoped {
            st.unverified.extend(std::mem::take(&mut st.installed));
            if !st.unverified.is_empty() {
                st.legacy_installed = st.unverified.clone();
            }
        }
        st.installed_for = st.install_path.clone();
        st.verify_records();
        st
    }

    fn from_saved(bytes: &[u8]) -> Option<Self> {
        let saved: Value = serde_json::from_slice(bytes).ok()?;
        let mut st: Self = serde_json::from_value(saved.clone()).ok()?;
        let split = |records: &mut HashMap<String, Installed>, saved: &Value| -> HashMap<String, Installed> {
            let flagged = |key: &str| saved[key]["unverified"] == true;
            let keys: Vec<String> = records.keys().filter(|k| flagged(k)).cloned().collect();
            keys.into_iter().filter_map(|k| records.remove_entry(&k)).collect()
        };
        st.unverified = split(&mut st.installed, &saved["installed"]);
        for (game, records) in &mut st.other_installs {
            let unverified = split(records, &saved["other_installs"][game.to_string_lossy().as_ref()]);
            if !unverified.is_empty() {
                st.other_unverified.insert(game.clone(), unverified);
            }
        }
        Some(st)
    }

    /// Unverified records are saved beside the others, so going back to an older
    /// build finds its whole list, and the flag keeps them apart in this one.
    fn to_saved(&self) -> serde_json::Result<Value> {
        let mut saved = serde_json::to_value(self)?;
        let add = |target: &mut Value, records: &HashMap<String, Installed>| -> serde_json::Result<()> {
            for (key, rec) in records {
                let mut rec = serde_json::to_value(rec)?;
                rec["unverified"] = true.into();
                target[key.as_str()] = rec;
            }
            Ok(())
        };
        add(&mut saved["installed"], &self.unverified)?;
        for (game, records) in &self.other_unverified {
            add(&mut saved["other_installs"][game.to_string_lossy().as_ref()], records)?;
        }
        Ok(saved)
    }

    /// Exclusive lock on the settings folder, shared by every copy of the app.
    /// Held across reload -> change -> save so no copy can overwrite another's change.
    pub fn lock_settings() -> anyhow::Result<fs::File> {
        let dir = Self::dir();
        fs::create_dir_all(&dir)?;
        let file = fs::OpenOptions::new().create(true).write(true).truncate(false).open(dir.join("state.lock"))?;
        file.lock()?;
        Ok(file)
    }

    pub fn held_questie_db(&self) -> Option<u64> {
        let path = Path::new(self.install_path.as_deref()?);
        let key = self.questie_db_holds.get(path)?;
        if !self.pinned.contains(key) && !self.ignored.contains(key) {
            return None;
        }
        key.strip_prefix("curse:")?.parse().ok()
    }

    fn remember_questie_db_hold(&mut self) {
        let held = |key: &str| self.pinned.contains(key) || self.ignored.contains(key);
        self.questie_db_holds.retain(|_, key| held(key));
        self.other_curse_holds.retain(|key| held(key));
        let Some(path) = &self.install_path else { return };
        let Some(hit) = crate::sources::curseforge::folder_match(path, "QuestieDB") else { return };
        let key = format!("curse:{}", hit.mod_id);
        if held(&key) {
            self.questie_db_holds.entry(path.into()).or_insert(key);
        }
    }

    pub fn save(&mut self) -> anyhow::Result<()> {
        self.save_to(&Self::dir())
    }

    /// Write the settings atomically. The last good copy is kept as `state.json.bak`:
    /// it is only replaced by a current file that still reads back as valid, so a
    /// corrupt file can never overwrite the only good copy.
    pub fn save_to(&mut self, dir: &Path) -> anyhow::Result<()> {
        self.remember_questie_db_hold();
        fs::create_dir_all(dir)?;
        let tmp = dir.join("state.json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(&self.to_saved()?)?)?;
        let final_path = dir.join("state.json");
        let current_is_valid = fs::read(&final_path)
            .map(|b| serde_json::from_slice::<AppState>(&b).is_ok())
            .unwrap_or(false);
        if current_is_valid {
            let _ = fs::copy(&final_path, dir.join("state.json.bak"));
        }
        // Rust's rename replaces an existing file on Windows, so the state file is
        // never missing part-way through a save.
        fs::rename(&tmp, &final_path)?;
        Ok(())
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("af-state-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_relative_legacy_selection_cannot_identify_a_game_after_restart() {
        let dir = scratch("relative-game");
        let mut st = AppState::default();
        st.install_path = Some("./_forever_".into());
        st.installed.insert("cat:questie-trace".into(), Installed::default());
        st.pinned.insert("cat:questie-trace".into());
        st.save_to(&dir).unwrap();
        let mut loaded = AppState::load_from(&dir);
        assert!(loaded.install_path.is_none());
        loaded.select_install(dir.join("_forever_").to_str().unwrap().into());
        assert!(loaded.installed.is_empty());
        assert!(loaded.pinned.contains("cat:questie-trace"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn records_saved_with_a_relative_game_folder_are_kept_for_the_game_selected_next() {
        let dir = scratch("relative-records");
        let key = "github:someone/MyDemo";
        fs::write(dir.join("state.json"), serde_json::json!({
            "install_path": "./_forever_", "pinned": [key], "ignored": [],
            "installed": { key: { "source": "github", "source_id": "someone/MyDemo", "version": "1", "folders": ["MyDemo"], "installed_at": 1_795_000_000 } }
        }).to_string()).unwrap();
        AppState::load_from(&dir).save_to(&dir).unwrap();
        let mut st = AppState::load_from(&dir);
        st.select_install(dir.join("_forever_").to_str().unwrap().into());
        st.save_to(&dir).unwrap();
        let mut st = AppState::load_from(&dir);
        assert!(st.installed.is_empty(), "nothing shows these are this game's files");
        st.save_to(&dir).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(dir.join("state.json")).unwrap()).unwrap();
        assert_eq!(saved["installed"][key]["source_id"], "someone/MyDemo");
        assert_eq!(saved["pinned"][0], key);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_corrupt_settings_file_does_not_overwrite_the_good_backup() {
        let dir = scratch("keep-backup");
        let mut good = AppState::default();
        good.allow_prerelease = true;
        good.save_to(&dir).unwrap();
        good.save_to(&dir).unwrap(); // the good copy is now also the backup
        fs::write(dir.join("state.json"), "{ not json").unwrap();
        // Saving over a corrupt file must leave the good backup in place.
        AppState::default().save_to(&dir).unwrap();
        let backup: AppState = serde_json::from_slice(&fs::read(dir.join("state.json.bak")).unwrap()).unwrap();
        assert!(backup.allow_prerelease);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_falls_back_to_the_backup_when_the_main_file_is_corrupt() {
        let dir = scratch("fallback");
        let mut good = AppState::default();
        good.auto_update = true;
        good.save_to(&dir).unwrap();
        good.save_to(&dir).unwrap();
        fs::write(dir.join("state.json"), "broken").unwrap();
        assert!(AppState::load_from(&dir).auto_update);
        let _ = fs::remove_dir_all(&dir);
    }
}

