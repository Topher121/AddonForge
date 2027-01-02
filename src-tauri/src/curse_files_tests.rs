//! Issue #15, end to end: a real update check over a fixture game folder,
//! against a local stand-in for the CurseForge API. `end_to_end!` switches
//! CurseForge on for each of these tests alone, so they need no key.

use super::*;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};

/// Tests that run with CurseForge switched on. The game folder is read on a
/// blocking thread, so the switch goes on every thread the test's runtime
/// starts, as well as the test's own (`StandIn::start`).
macro_rules! end_to_end {
    ($($(#[$note:meta])* async fn $name:ident() $body:block)*) => {$(
        $(#[$note])*
        #[test]
        fn $name() {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .on_thread_start(|| sources::curseforge::STAND_IN.set(true))
                .build()
                .unwrap()
                .block_on(async $body)
        }
    )*};
}

/// A release file on the stand-in: project, file id, name, folders it holds.
#[derive(Clone)]
pub(super) struct Release {
    pub project: u64,
    pub file: u64,
    pub name: &'static str,
    pub folders: Vec<(&'static str, u32)>,
}

/// What the stand-in publishes: (project, newest Forever file id, its name,
/// whether third-party downloads are allowed).
pub(super) type Offer = (u64, u64, &'static str, bool);

type Requests = Arc<std::sync::Mutex<Vec<(String, Value)>>>;

/// Only one test at a time may point the API somewhere.
static SERVER: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(super) struct StandIn {
    requests: Requests,
    _alone: std::sync::MutexGuard<'static, ()>,
}

impl Drop for StandIn {
    fn drop(&mut self) {
        sources::curseforge::STAND_IN.set(false);
        *sources::curseforge::TEST_BASE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

impl StandIn {
    /// Nowhere to send anything, so every request fails.
    pub fn down() -> StandIn {
        let alone = SERVER.lock().unwrap_or_else(|e| e.into_inner());
        StandIn { requests: Requests::default(), _alone: alone }
    }

    pub fn start(releases: Vec<Release>, offers: Vec<Offer>) -> StandIn {
        let alone = SERVER.lock().unwrap_or_else(|e| e.into_inner());
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Requests::default();
        let seen = requests.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream);
                let mut first = String::new();
                reader.read_line(&mut first).unwrap();
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':') {
                        if name.eq_ignore_ascii_case("content-length") {
                            length = value.trim().parse().unwrap();
                        }
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let path = first.split_whitespace().nth(1).unwrap_or_default().to_string();
                seen.lock().unwrap().push((path.clone(), body.clone()));
                let answer = if path.contains("/fingerprints/") {
                    matches(&releases, &body)
                } else {
                    mods(&offers)
                }
                .to_string();
                let _ = write!(reader.get_mut(), "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len());
            }
        });
        *sources::curseforge::TEST_BASE.lock().unwrap_or_else(|e| e.into_inner()) = Some(format!("http://{address}/v1"));
        sources::curseforge::STAND_IN.set(true);
        StandIn { requests, _alone: alone }
    }

    /// The fingerprint lists asked about, one per request.
    pub fn fingerprint_requests(&self) -> Vec<Vec<u64>> {
        self.requests.lock().unwrap().iter()
            .filter(|(path, _)| path.contains("/fingerprints/"))
            .map(|(_, body)| body["fingerprints"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect())
            .collect()
    }
}

/// Every file that holds any of the fingerprints asked about.
fn matches(releases: &[Release], body: &Value) -> Value {
    let asked: Vec<u64> = body["fingerprints"].as_array().unwrap().iter().filter_map(Value::as_u64).collect();
    let found: Vec<Value> = releases.iter()
        .filter(|r| r.folders.iter().any(|(_, fp)| asked.contains(&(*fp as u64))))
        .map(|r| json!({ "id": r.project, "file": {
            "id": r.file, "modId": r.project, "displayName": r.name, "fileName": r.name,
            "modules": r.folders.iter().map(|(n, fp)| json!({ "name": n, "fingerprint": fp })).collect::<Vec<_>>(),
        }}))
        .collect();
    json!({ "data": { "exactMatches": found } })
}

fn mods(offers: &[Offer]) -> Value {
    let mods: Vec<Value> = offers.iter()
        .map(|(project, file, name, allowed)| json!({
            "id": project, "name": name, "allowModDistribution": allowed,
            "latestFiles": [{ "id": file, "displayName": name, "fileName": name, "releaseType": 1,
                "fileDate": "2027-01-01T00:00:00Z", "downloadUrl": "https://example.test/addon.zip",
                "sortableGameVersions": [{ "gameVersionTypeId": sources::curseforge::FOREVER_TYPE }] }],
        }))
        .collect();
    json!({ "data": mods })
}

/// A throwaway game folder. Each addon is (folder, TOC lines after the title).
pub(super) struct Game(pub PathBuf);

impl Drop for Game {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Game {
    pub fn new(name: &str, addons: &[(&str, &str)]) -> Game {
        let root = std::env::temp_dir().join(format!("af-curse-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let game = Game(root);
        for (folder, toc) in addons {
            game.write(folder, toc);
        }
        game
    }

    pub fn write(&self, folder: &str, toc: &str) {
        let dir = self.0.join("Interface/AddOns").join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{folder}.toc")), format!("## Title: {folder}\n{toc}\n")).unwrap();
    }

    pub fn fp(&self, folder: &str) -> u32 {
        fingerprint::folder_fingerprint(&self.0.join("Interface/AddOns").join(folder)).unwrap()
    }

    pub fn state(&self) -> AppState {
        let mut st = AppState::default();
        st.select_install(self.0.to_str().unwrap().into());
        st
    }

    /// A release holding these folders exactly as they are on disk now.
    pub fn release(&self, project: u64, file: u64, name: &'static str, folders: &[&'static str]) -> Release {
        Release { project, file, name, folders: folders.iter().map(|f| (*f, self.fp(f))).collect() }
    }
}

pub(super) fn app(st: &AppState) -> Shared {
    Arc::new(App {
        client: reqwest::Client::builder().no_proxy().build().unwrap(),
        state: Mutex::new(st.clone()),
        catalog: Mutex::new(Some((catalog::bundled(), "fixture"))),
        stats: Mutex::new(None),
        icon_cache: Mutex::new(HashMap::new()),
    })
}

/// The same steps as the `check_updates` command.
async fn check(app: &Shared) -> Vec<Package> {
    refresh_fingerprints(app).await;
    let mut pkgs = scan_packages(app).await.unwrap();
    let cat = catalog_cached(app).await;
    check_all(app.clone(), &mut pkgs, &cat).await;
    pkgs
}

fn row<'a>(pkgs: &'a [Package], folder: &str) -> &'a Package {
    pkgs.iter().find(|p| p.folders.iter().any(|f| f == folder)).unwrap()
}

// The four from the report: folder, TOC, project, file id, CurseForge file name.
const REPORTED: [(&str, &str, u64, u64, &str); 4] = [
    ("ForeverDungeonJournal", "## Version: 4.0.3", 1707971, 10662723, "DungeonJournal4.0.3.zip"),
    ("ItemTree", "## Version: v1.4.8", 1711215, 10613256, "v1.4.8-forever"),
    ("LFGForever", "## Version: 4.6.0\n## X-Curse-Project-ID: 1707849", 1707849, 10750184, "LFGForever.zip"),
    ("OpenMap", "## Version: v0.8.19.2\n## X-Curse-Project-ID: 1735937", 1735937, 10415838, "OpenMap v0.8.19.2 (WoW Forever)"),
];

fn reported_game(name: &str) -> Game {
    let mut addons: Vec<(&str, &str)> = REPORTED.iter().map(|r| (r.0, r.1)).collect();
    // No catalogue entry and no ids: only its fingerprint says what it is.
    addons.push(("FixtureUnknown", "## Version: 2.0.4"));
    Game::new(name, &addons)
}

fn offers(allowed: bool) -> Vec<Offer> {
    let mut out: Vec<Offer> = REPORTED.iter().map(|r| (r.2, r.3, r.4, allowed)).collect();
    out.push((100, 5000, "FixtureUnknown-2.0.4", allowed));
    out
}

fn releases(game: &Game, installed: impl Fn(u64) -> u64) -> Vec<Release> {
    let mut out: Vec<Release> = REPORTED.iter().map(|r| game.release(r.2, installed(r.3), r.4, &[r.0])).collect();
    out.push(game.release(100, installed(5000), "FixtureUnknown-2.0.4", &["FixtureUnknown"]));
    out
}

// Addons AddonForge installed itself. Their projects are this file's own, so
// nothing cached by another test answers.

/// A saved state as build 0.4.4-b48 writes it: source, project, version name,
/// folders and time. No file id. Each install is (folder, project, version).
fn managed_by_b48(game: &Game, installs: &[(&str, u64, &str)]) -> AppState {
    let installed: serde_json::Map<String, Value> = installs.iter()
        .map(|(folder, project, version)| (format!("curse:{project}"), json!({
            "source": "curse", "source_id": project.to_string(), "version": version,
            "folders": [folder], "installed_at": 1_798_000_000u64,
        })))
        .collect();
    serde_json::from_value(json!({ "install_path": game.0.to_str().unwrap(), "installed": installed })).unwrap()
}

fn outcome<'a>(pkgs: &'a [Package], folder: &str) -> (&'a str, bool) {
    let p = row(pkgs, folder);
    (p.status.as_str(), p.update_available)
}

end_to_end! {

async fn the_four_reported_files_are_up_to_date_after_one_combined_request() {
    let game = reported_game("reported");
    let server = StandIn::start(releases(&game, |id| id), offers(true));
    let pkgs = check(&app(&game.state())).await;

    let asked = server.fingerprint_requests();
    assert_eq!(asked.len(), 1, "one fingerprint request per check");
    let mut want: Vec<u64> = REPORTED.iter().map(|r| game.fp(r.0) as u64).chain([game.fp("FixtureUnknown") as u64]).collect();
    want.sort_unstable();
    assert_eq!(asked[0], want);

    for (folder, ..) in REPORTED {
        let p = row(&pkgs, folder);
        assert_eq!((p.status.as_str(), p.update_available), ("ok", false), "{folder}");
    }
    let unknown = row(&pkgs, "FixtureUnknown");
    assert_eq!(unknown.source, Some(Source::Curse(100)));
    assert_eq!(unknown.status, "ok");
}

async fn an_older_file_with_the_same_name_is_still_an_update() {
    // The TOC says what the offered name says too: only the ids differ.
    let game = reported_game("same-name");
    game.write("LFGForever", "## Version: LFGForever\n## X-Curse-Project-ID: 1707849");
    let _server = StandIn::start(releases(&game, |id| id - 1), offers(true));
    let pkgs = check(&app(&game.state())).await;
    for (folder, ..) in REPORTED {
        let p = row(&pkgs, folder);
        assert_eq!((p.status.as_str(), p.update_available), ("update", true), "{folder}");
    }
}

async fn pinned_and_ignored_rows_keep_their_marks_and_ignored_ones_are_not_asked_about() {
    let game = reported_game("held");
    let server = StandIn::start(releases(&game, |id| id), offers(true));
    let mut st = game.state();
    st.pinned.insert("cat:itemtree".into());
    st.ignored.insert("cat:dungeon-journal".into());
    let pkgs = check(&app(&st)).await;
    let pinned = row(&pkgs, "ItemTree");
    assert!(pinned.pinned && !pinned.update_available);
    assert!(row(&pkgs, "ForeverDungeonJournal").ignored);
    assert!(!server.fingerprint_requests()[0].contains(&(game.fp("ForeverDungeonJournal") as u64)));
}

async fn link_only_downloads_compare_file_ids_too() {
    // Projects of their own, so nothing cached by another test answers.
    let game = Game::new("optout", &[
        ("SameFile", "## Version: 1.0\n## X-Curse-Project-ID: 880001"),
        ("OldFile", "## Version: 1.0\n## X-Curse-Project-ID: 880002"),
    ]);
    let releases = vec![
        game.release(880001, 11, "Forever.zip", &["SameFile"]),
        game.release(880002, 20, "Forever.zip", &["OldFile"]),
    ];
    let _server = StandIn::start(releases, vec![(880001, 11, "Forever.zip", false), (880002, 22, "Forever.zip", false)]);
    let pkgs = check(&app(&game.state())).await;
    assert_eq!(row(&pkgs, "SameFile").status, "curse-only");
    assert_eq!(row(&pkgs, "OldFile").status, "curse-update");
}

async fn link_only_downloads_do_not_offer_an_older_file_as_an_update() {
    let game = Game::new("optout-older", &[
        ("NewerBeta", "## Version: 1.1\n## X-Curse-Project-ID: 880003"),
        ("NewerBetaNoVersion", "## X-Curse-Project-ID: 880004"),
    ]);
    let releases = vec![
        game.release(880003, 30, "BetaFile-1.1", &["NewerBeta"]),
        game.release(880004, 40, "BetaFile-1.1", &["NewerBetaNoVersion"]),
    ];
    let _server = StandIn::start(releases, vec![
        (880003, 20, "BetaFile-1.0", false),
        (880004, 20, "BetaFile-1.0", false),
    ]);
    let pkgs = check(&app(&game.state())).await;
    let beta = row(&pkgs, "NewerBeta");
    assert_eq!(beta.status, "curse-only");
    assert_eq!(beta.note, "CurseForge lists BetaFile-1.0; you have 1.1.");
    assert_eq!(row(&pkgs, "NewerBetaNoVersion").status, "curse-only");
}

async fn a_managed_install_sees_a_new_file_with_the_same_name_in_one_request() {
    let game = Game::new("managed-same-name", &[
        ("Reused", "## Version: 4.6.0"),
        ("Current", "## Version: 4.6.0"),
        ("Skipped", "## Version: 1"),
        ("Stranger", "## Version: 1"),
    ]);
    let releases = vec![
        game.release(881001, 10, "Reused.zip", &["Reused"]),
        game.release(881002, 20, "Current.zip", &["Current"]),
    ];
    let server = StandIn::start(releases, vec![
        (881001, 11, "Reused.zip", true),
        (881002, 20, "Current.zip", true),
        (881003, 31, "Skipped.zip", true),
    ]);
    let mut st = managed_by_b48(&game, &[
        ("Reused", 881001, "Reused.zip"),
        ("Current", 881002, "Current.zip"),
        ("Skipped", 881003, "Skipped.zip"),
    ]);
    st.ignored.insert("curse:881003".into());
    let before = serde_json::to_value(&st.installed).unwrap();
    let app = app(&st);
    let pkgs = check(&app).await;

    assert_eq!(outcome(&pkgs, "Reused"), ("update", true));
    assert_eq!(outcome(&pkgs, "Current"), ("ok", false));
    assert!(row(&pkgs, "Reused").managed && row(&pkgs, "Current").managed);
    assert_eq!(row(&pkgs, "Reused").source, Some(Source::Curse(881001)));
    let asked = server.fingerprint_requests();
    assert_eq!(asked.len(), 1, "one fingerprint request per check");
    let mut want: Vec<u64> = ["Reused", "Current", "Stranger"].map(|f| game.fp(f) as u64).into();
    want.sort_unstable();
    assert_eq!(asked[0], want, "ignored installs are not asked about");
    // Nothing from CurseForge joins the saved records.
    assert_eq!(serde_json::to_value(&app.state.lock().await.installed).unwrap(), before);
}

async fn a_managed_install_that_cannot_be_identified_still_compares_names() {
    let game = Game::new("managed-unknown", &[("EditedSame", "## Version: 1"), ("EditedNew", "## Version: 1")]);
    let _server = StandIn::start(vec![], vec![
        (881011, 11, "Edited.zip", true),
        (881012, 12, "Edited-2.zip", true),
    ]);
    let st = managed_by_b48(&game, &[("EditedSame", 881011, "Edited.zip"), ("EditedNew", 881012, "Edited-1.zip")]);
    let pkgs = check(&app(&st)).await;
    assert_eq!(outcome(&pkgs, "EditedSame"), ("ok", false));
    assert_eq!(outcome(&pkgs, "EditedNew"), ("update", true));
}

async fn a_managed_release_that_changes_no_code_is_still_offered_by_its_name() {
    let game = Game::new("managed-art", &[("ArtOnly", "## Version: 1"), ("UpdatedOutside", "## Version: 2")]);
    // A fingerprint covers code only, so both ArtOnly files hold what is on disk.
    let releases = vec![
        game.release(881021, 10, "Art-1.zip", &["ArtOnly"]),
        game.release(881021, 11, "Art-2.zip", &["ArtOnly"]),
        // Updated by another app since AddonForge installed Out-1.
        game.release(881022, 21, "Out-2.zip", &["UpdatedOutside"]),
    ];
    let _server = StandIn::start(releases, vec![(881021, 11, "Art-2.zip", true), (881022, 21, "Out-2.zip", true)]);
    let st = managed_by_b48(&game, &[("ArtOnly", 881021, "Art-1.zip"), ("UpdatedOutside", 881022, "Out-1.zip")]);
    let pkgs = check(&app(&st)).await;
    assert_eq!(outcome(&pkgs, "ArtOnly"), ("update", true));
    assert_eq!(outcome(&pkgs, "UpdatedOutside"), ("ok", false), "the offered file is already on disk");
}

async fn a_managed_link_only_addon_offers_a_newer_file_and_never_an_older_one() {
    let game = Game::new("managed-optout", &[("LinkNewer", "## Version: 1.0"), ("LinkOlder", "## Version: 1.1")]);
    let releases = vec![
        game.release(881031, 50, "Link.zip", &["LinkNewer"]),
        game.release(881032, 60, "Link-1.1", &["LinkOlder"]),
    ];
    let _server = StandIn::start(releases, vec![(881031, 51, "Link.zip", false), (881032, 55, "Link-1.0", false)]);
    let st = managed_by_b48(&game, &[("LinkNewer", 881031, "Link.zip"), ("LinkOlder", 881032, "Link-1.1")]);
    let pkgs = check(&app(&st)).await;
    assert_eq!(row(&pkgs, "LinkNewer").status, "curse-update");
    assert_eq!(row(&pkgs, "LinkOlder").status, "curse-only");
}

async fn an_update_just_installed_is_not_judged_by_the_files_it_replaced() {
    let game = Game::new("managed-after-update", &[("Replaced", "## Version: 1")]);
    let releases = vec![game.release(881041, 10, "Replaced.zip", &["Replaced"])];
    let _server = StandIn::start(releases, vec![(881041, 11, "Replaced.zip", true)]);
    let st = managed_by_b48(&game, &[("Replaced", 881041, "Replaced.zip")]);
    let app = app(&st);
    assert_eq!(outcome(&check(&app).await, "Replaced"), ("update", true));

    // The steps of an update, with the download already on disk.
    let zip = game.0.join("Replaced.zip");
    let mut archive = zip::ZipWriter::new(std::fs::File::create(&zip).unwrap());
    archive.start_file("Replaced/Replaced.toc", zip::write::SimpleFileOptions::default()).unwrap();
    archive.write_all(b"## Title: Replaced\n## Version: 2\n").unwrap();
    archive.finish().unwrap();
    let placed = {
        let _lock = install::lock_addons(&game.0.join("Interface/AddOns")).unwrap();
        place_package_locked(&zip, game.0.to_str().unwrap(), &st, &catalog::bundled(), "curse:881041", &Source::Curse(881041)).unwrap()
    };
    let mut record = st.installed["curse:881041"].clone();
    record.folders = placed.folders;
    record_install(&mut *app.state.lock().await, "curse:881041", &record);

    let after = refreshed(&app, &st, "curse:881041").await.unwrap();
    assert_eq!((after.status.as_str(), after.update_available), ("ok", false));
}

}
