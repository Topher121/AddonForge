//! Issue #15, the parts that work in builds without a CurseForge key.

use super::curse_files_tests::{app, Game, Release, StandIn};
use super::*;

fn offered(name: &str, file_id: Option<u64>) -> Remote {
    Remote {
        version: name.into(), download_url: "https://example.test/a.zip".into(), filename: "a.zip".into(),
        forever: Some(true), prerelease: false, file_id,
    }
}

/// The row that holds `folder`, as a CurseForge row of `project` whether or
/// not this build has a key.
fn curse_row(st: &AppState, game: &Game, folder: &str, project: u64) -> Package {
    let folders = wow::scan_addons(&game.0);
    let mut pkg = build_packages(st, &catalog::bundled(), &folders).into_iter()
        .find(|p| p.folders.iter().any(|f| f == folder)).unwrap();
    pkg.source = Some(Source::Curse(project));
    pkg
}

async fn look_up(game: &Game, releases: Vec<Release>, discover: &[&str], known: &[&str]) -> usize {
    let _server = StandIn::start(releases, vec![]);
    let hash = |names: &[&str]| names.iter().map(|n| (n.to_string(), game.fp(n))).collect::<Vec<_>>();
    let install = game.0.to_str().unwrap();
    sources::curseforge::match_fingerprints(&app(&game.state()).client, install, &hash(discover), &hash(known)).await.unwrap()
}

fn checked(game: &Game, mut pkg: Package, remote: Remote) -> bool {
    pkg.installed_curse = installed_curse_files(game.0.to_str().unwrap(), &pkg);
    apply_remote(&mut pkg, remote, None);
    pkg.update_available
}

#[tokio::test]
async fn one_request_carries_unknown_and_known_folders() {
    let game = Game::new("unit-one", &[("Known", "## Version: 1"), ("Unknown", "## Version: 2")]);
    let server = StandIn::start(vec![game.release(1, 10, "a", &["Known"]), game.release(2, 20, "b", &["Unknown"])], vec![]);
    let install = game.0.to_str().unwrap();
    let found = sources::curseforge::match_fingerprints(
        &app(&game.state()).client, install,
        &[("Unknown".into(), game.fp("Unknown"))], &[("Known".into(), game.fp("Known"))],
    ).await.unwrap();
    assert_eq!(found, 1, "only the unknown folder is discovered");
    assert_eq!(server.fingerprint_requests().len(), 1);
    assert_eq!(server.fingerprint_requests()[0].len(), 2);
    assert!(sources::curseforge::folder_match(install, "Known").is_none());
    assert_eq!(sources::curseforge::folder_files(install, "Known")[0].file_id, 10);
}

#[tokio::test]
async fn file_ids_decide_and_names_are_the_fallback() {
    let game = Game::new("unit-ids", &[("LFGForever", "## Version: 4.6.0")]);
    let row = || curse_row(&game.state(), &game, "LFGForever", 7);
    // Nothing known about the installed file: names, as before.
    assert!(checked(&game, row(), offered("LFGForever.zip", Some(11))));
    assert!(!checked(&game, row(), offered("LFGForever-4.6.0.zip", Some(11))));

    look_up(&game, vec![game.release(7, 10, "LFGForever.zip", &["LFGForever"])], &[], &["LFGForever"]).await;
    assert!(!checked(&game, row(), offered("LFGForever.zip", Some(10))));
    assert!(checked(&game, row(), offered("LFGForever.zip", Some(11))));
    // Even when the TOC version matches the offered name.
    assert!(checked(&game, row(), offered("LFGForever-4.6.0.zip", Some(11))));
    // The source can't say which file it offers: names again.
    assert!(!checked(&game, row(), offered("LFGForever.zip", None)));

    // Installed by AddonForge: the looked-up file counts until it is replaced.
    let mut managed = row();
    managed.managed = true;
    let install = game.0.to_str().unwrap();
    assert_eq!(installed_curse_files(install, &managed)[0].file_id, 10);
    sources::curseforge::forget_files(install, &["LFGForever".into()]);
    assert!(installed_curse_files(install, &managed).is_empty());
    look_up(&game, vec![game.release(7, 10, "LFGForever.zip", &["LFGForever"])], &[], &["LFGForever"]).await;
    // A match for a different project says nothing about this row.
    assert!(installed_curse_files(game.0.to_str().unwrap(), &curse_row(&game.state(), &game, "LFGForever", 8)).is_empty());
}

#[tokio::test]
async fn a_folder_that_changed_loses_its_file_even_if_the_next_lookup_fails() {
    let game = Game::new("unit-changed", &[("Changed", "## Version: 1"), ("Same", "## Version: 1")]);
    let releases = vec![game.release(7, 10, "a", &["Changed"]), game.release(8, 20, "b", &["Same"])];
    look_up(&game, releases, &[], &["Changed", "Same"]).await;
    game.write("Changed", "## Version: 2");
    let install = game.0.to_str().unwrap();
    let folders: Vec<(String, u32)> = ["Changed", "Same"].map(|f| (f.to_string(), game.fp(f))).into();
    let _server = StandIn::down();
    assert!(sources::curseforge::match_fingerprints(&app(&game.state()).client, install, &[], &folders).await.is_err());
    assert!(sources::curseforge::folder_files(install, "Changed").is_empty());
    assert_eq!(sources::curseforge::folder_files(install, "Same")[0].file_id, 20);
}

#[tokio::test]
async fn folders_left_identical_between_releases_do_not_pick_the_file() {
    let game = Game::new("unit-modules", &[
        ("Main", "## Version: 2"),
        ("Main_Data", "## Version: 1\n## Dependencies: Main"),
    ]);
    // File 1 shipped an older Main with the same data module as file 2.
    let mut old = game.release(7, 1, "Main.zip", &["Main", "Main_Data"]);
    old.folders[0].1 = old.folders[0].1.wrapping_add(1);
    let new = game.release(7, 2, "Main.zip", &["Main", "Main_Data"]);
    for releases in [vec![old.clone(), new.clone()], vec![new.clone(), old.clone()]] {
        look_up(&game, releases, &[], &["Main", "Main_Data"]).await;
        let row = || curse_row(&game.state(), &game, "Main", 7);
        assert!(!checked(&game, row(), offered("Main.zip", Some(2))));
        assert!(checked(&game, row(), offered("Main.zip", Some(1))));
    }
    // The same contents uploaded twice: either id is what is installed.
    let again = game.release(7, 3, "Main.zip", &["Main", "Main_Data"]);
    look_up(&game, vec![new, again], &[], &["Main", "Main_Data"]).await;
    let row = || curse_row(&game.state(), &game, "Main", 7);
    assert!(!checked(&game, row(), offered("Main.zip", Some(2))));
    assert!(!checked(&game, row(), offered("Main.zip", Some(3))));
    assert!(checked(&game, row(), offered("Main.zip", Some(4))));
}

#[tokio::test]
async fn an_unmatched_main_folder_leaves_names_but_no_exact_file() {
    let game = Game::new("unit-edited", &[
        ("Main", "## Version: 2"),
        ("Main_Data", "## Version: 1\n## Dependencies: Main"),
    ]);
    look_up(&game, vec![game.release(7, 1, "Main-1.zip", &["Main_Data"])], &[], &["Main", "Main_Data"]).await;
    let row = || curse_row(&game.state(), &game, "Main", 7);
    assert!(!checked(&game, row(), offered("Main-1.zip", Some(2))));
    assert!(checked(&game, row(), offered("Main-3.zip", Some(3))));
}

#[tokio::test]
async fn questie_releases_do_not_change_how_its_database_is_matched() {
    let game = Game::new("unit-questie", &[("Questie", "## Version: 1"), ("QuestieDB", "## Version: 1")]);
    let database = game.release(100, 1, "QuestieDB", &["QuestieDB"]);
    let bundle = game.release(334372, 2, "Questie", &["Questie", "QuestieDB"]);
    // Both hold the database; the later answer wins, as it did before.
    look_up(&game, vec![database, bundle], &["QuestieDB"], &["Questie"]).await;
    let found = sources::curseforge::folder_match(game.0.to_str().unwrap(), "QuestieDB").unwrap();
    assert_eq!(found.mod_id, 334372);
}

#[tokio::test]
async fn asking_about_known_folders_does_not_change_what_an_unknown_one_is() {
    let game = Game::new("unit-shared", &[("SharedLib", "## Version: 1"), ("BigAddon", "## Version: 1")]);
    let own = game.release(100, 1, "SharedLib", &["SharedLib"]);
    // Another project bundles the very same library.
    let bundle = game.release(200, 2, "BigAddon", &["BigAddon", "SharedLib"]);
    for releases in [vec![own.clone(), bundle.clone()], vec![bundle.clone(), own.clone()]] {
        look_up(&game, releases, &["SharedLib"], &["BigAddon"]).await;
        let found = sources::curseforge::folder_match(game.0.to_str().unwrap(), "SharedLib").unwrap();
        assert_eq!(found.mod_id, 100);
    }
    // Found only inside the bundle, it is still matched there.
    look_up(&game, vec![bundle], &["SharedLib"], &["BigAddon"]).await;
    assert_eq!(sources::curseforge::folder_match(game.0.to_str().unwrap(), "SharedLib").unwrap().mod_id, 200);
}

#[test]
fn which_folders_are_fingerprinted() {
    let game = Game::new("unit-targets", &[
        ("Unknown", "## Version: 1"), ("Curse", "## Version: 1"), ("Held", "## Version: 1"),
        ("Mine", "## Version: 1"), ("Other", "## Version: 1"),
    ]);
    let mut pkgs = build_packages(&game.state(), &Catalog::default(), &wow::scan_addons(&game.0));
    for p in &mut pkgs {
        match p.folders[0].as_str() {
            "Curse" => p.source = Some(Source::Curse(1)),
            "Held" => (p.source, p.ignored) = (Some(Source::Curse(2)), true),
            // Our own CurseForge install keeps no file id, so it is asked about.
            "Mine" => (p.source, p.managed) = (Some(Source::Curse(3)), true),
            "Other" => p.source = Some(Source::Wowi(4)),
            _ => {}
        }
    }
    let (discover, known) = fingerprint_targets(&pkgs);
    assert_eq!(discover, ["Unknown"]);
    assert_eq!(known, ["Curse", "Mine"]);
}
