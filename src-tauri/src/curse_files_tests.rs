//! Issue #15, end to end: a real update check over a fixture game folder,
//! against a local stand-in for the CurseForge API. Builds without a key have
//! CurseForge switched off, so there these return early; run them with any
//! value in `ADDONFORGE_CURSEFORGE_KEY`.

use super::*;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};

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

#[tokio::test]
async fn the_four_reported_files_are_up_to_date_after_one_combined_request() {
    if !sources::curseforge::available() {
        return;
    }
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

#[tokio::test]
async fn an_older_file_with_the_same_name_is_still_an_update() {
    if !sources::curseforge::available() {
        return;
    }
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

#[tokio::test]
async fn pinned_and_ignored_rows_keep_their_marks_and_ignored_ones_are_not_asked_about() {
    if !sources::curseforge::available() {
        return;
    }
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

#[tokio::test]
async fn link_only_downloads_compare_file_ids_too() {
    if !sources::curseforge::available() {
        return;
    }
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

#[tokio::test]
async fn link_only_downloads_do_not_offer_an_older_file_as_an_update() {
    if !sources::curseforge::available() {
        return;
    }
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
