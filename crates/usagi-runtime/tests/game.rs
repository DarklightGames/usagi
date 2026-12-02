//! Finding a game's folders and its `Paths`.

use std::fs;
use std::path::Path;

use tempfile::TempDir;
use usagi_pkg::SearchPath;
use usagi_runtime::Game;
use usagi_runtime::game::{find_ci, search_paths};

/// A game in `root`, whose `System/Default.ini` has these `Paths`.
fn game(root: &Path, paths: &[&str]) {
    let system = root.join("System");
    fs::create_dir_all(&system).unwrap();
    let lines: String = paths.iter().map(|p| format!("Paths={}\r\n", p)).collect();
    fs::write(
        system.join("Default.ini"),
        format!("[Core.System]\r\n{}", lines),
    )
    .unwrap();
}

#[test]
fn a_game_and_its_paths() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join("MyGame");
    game(&root, &["../System/*.u", "../Textures/*.utx"]);
    fs::create_dir_all(root.join("Maps")).unwrap();
    let system = root.join("System");
    let expected = Game {
        root: root.clone(),
        mod_root: None,
        system: system.clone(),
        paths: vec![
            SearchPath::from_pattern(&system, "../System/*.u"),
            SearchPath::from_pattern(&system, "../Textures/*.utx"),
        ],
    };
    // From its folder, or any inside it.
    assert_eq!(Game::find(&root), Some(expected.clone()));
    assert_eq!(Game::find(&root.join("Maps")), Some(expected.clone()));
    assert_eq!(expected.name(), "MyGame");
    // A package's search paths are its game's.
    assert_eq!(search_paths(&system.join("Engine.u")), expected.paths);
    // The packages it finds are the ones on its paths.
    fs::write(system.join("Engine.u"), b"").unwrap();
    assert_eq!(
        expected.packages().available(),
        [system.join("../System/Engine.u")]
    );
}

#[test]
fn a_mod_changes_the_games_paths() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join("Game");
    game(&root, &["../System/*.u", "../Maps/*.rom"]);
    let mod_root = root.join("MyMod");
    let mod_system = mod_root.join("System");
    fs::create_dir_all(&mod_system).unwrap();
    fs::write(
        mod_system.join("Default.ini"),
        "[Core.System]\n+Paths=../MyMod/System/*.u\n-Paths=../Maps/*.rom\nOther=1\n",
    )
    .unwrap();
    let found = Game::find(&mod_system).unwrap();
    assert_eq!(found.root, root);
    assert_eq!(found.mod_root.as_deref(), Some(mod_root.as_path()));
    assert_eq!(found.name(), "MyMod");
    let system = root.join("System");
    assert_eq!(
        found.paths,
        [
            SearchPath::from_pattern(&system, "../System/*.u"),
            SearchPath::from_pattern(&system, "../MyMod/System/*.u"),
        ]
    );
}

#[test]
fn not_a_game() {
    let dir = TempDir::new().unwrap();
    // No `System/Default.ini` anywhere above.
    assert_eq!(Game::find(dir.path()), None);
    assert!(search_paths(&dir.path().join("Engine.u")).is_empty());
    // A `System` folder with no `Default.ini`.
    fs::create_dir_all(dir.path().join("System")).unwrap();
    assert_eq!(Game::find(dir.path()), None);
    // No path, and a path with no parent.
    assert_eq!(Game::find(Path::new("")), None);
    assert!(search_paths(Path::new("/")).is_empty());
    // A `Default.ini` that's a folder isn't one.
    fs::create_dir_all(dir.path().join("System").join("Default.ini")).unwrap();
    assert_eq!(Game::find(dir.path()), None);
}

#[cfg(unix)]
#[test]
fn a_default_ini_that_cant_be_read() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new().unwrap();
    let root = dir.path().join("Game");
    game(&root, &["*.u"]);
    let mod_root = root.join("Mod");
    game(&mod_root, &["*.u"]);
    let unreadable = |ini: &Path| fs::set_permissions(ini, fs::Permissions::from_mode(0o000));
    let game_ini = root.join("System").join("Default.ini");
    // Root can read anything: then there's nothing to check.
    unreadable(&game_ini).unwrap();
    if fs::read(&game_ini).is_ok() {
        return;
    }
    // The game's, under a mod; then the mod's own.
    assert_eq!(Game::find(&mod_root), None);
    unreadable(&mod_root.join("System").join("Default.ini")).unwrap();
    assert_eq!(Game::find(&mod_root), None);
}

#[test]
fn a_game_with_no_name() {
    let game = Game {
        root: "/".into(),
        mod_root: None,
        system: "/System".into(),
        paths: Vec::new(),
    };
    assert_eq!(game.name(), "");
}

#[test]
fn find_ci_gives_the_name_on_disk() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(root.join("loc.INT"), "").unwrap();
    assert_eq!(find_ci(root, "Loc.int"), Some(root.join("loc.INT")));
    assert_eq!(find_ci(root, "Other.int"), None);
    assert_eq!(find_ci(&root.join("Nowhere"), "Loc.int"), None);
    // An entry in exactly its case, where there's one (a file system that
    // keeps case apart can have both).
    fs::write(root.join("Loc.int"), "").unwrap();
    if fs::read_dir(root).unwrap().count() == 2 {
        assert_eq!(find_ci(root, "Loc.int"), Some(root.join("Loc.int")));
        assert_eq!(find_ci(root, "loc.INT"), Some(root.join("loc.INT")));
    }
}
