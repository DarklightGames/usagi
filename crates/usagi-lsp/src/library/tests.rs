//! Completion from a game's packages, built by `usagi-pkg`'s test builder.

use std::path::Path;
use std::time::{Duration, SystemTime};

use tempfile::TempDir;

use super::*;
use crate::common::builder::Builder;

/// A game with `Core.u` (`Object`), `Engine.u` (`Material`, `Texture`
/// extending it, with its `Format`, `Sound`, and `Loop`, which extends
/// itself) and `MyTex.utx`, with a group of textures.
pub(crate) fn game() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    for folder in ["System", "Textures", "Classes"] {
        std::fs::create_dir(dir.path().join(folder)).unwrap();
    }
    std::fs::write(
        dir.path().join("System").join("Default.ini"),
        "[Core.System]\r\nPaths=../System/*.u\r\nPaths=../Textures/*.utx\r\n",
    )
    .unwrap();
    let system = dir.path().join("System");

    let mut core = Builder::new();
    core.class("Object", 0, 0, Vec::new());
    core.write(&system, "Core.u");

    let mut engine = Builder::new();
    let object = engine.core_class("Object");
    let material = engine.class("Material", object, 0, Vec::new());
    let texture = engine.export(0, 0, "Texture");
    let byte = usagi_pkg::PropertyKind::Byte {
        enumeration: usagi_pkg::ObjectRef::Null,
    };
    let format = engine.property(texture, "Format", byte, 1, 0, 0);
    engine.set_class(texture, material, format, Vec::new());
    engine.class("Sound", object, 0, Vec::new());
    let looped = engine.export(0, 0, "Loop");
    engine.set_class(looped, looped, 0, Vec::new());
    engine.write(&system, "Engine.u");

    textures(dir.path(), &[]);
    dir
}

/// Writes `MyTex.utx`: textures `Walls.Brick`, `Walls.Stone`,
/// `Walls.Cracked.Crack`, `Old.Brick` and `Sky`, `Boom` (a sound), `Rock` (a static mesh, a class the engine declares in
/// C++ alone), `Knot` (a `Loop`), and `more` textures at the top.
pub(crate) fn textures(root: &Path, more: &[&str]) {
    let mut b = Builder::new();
    let engine = b.package("Engine");
    let texture = b.import("Core", "Class", engine, "Texture");
    let sound = b.import("Core", "Class", engine, "Sound");
    let group = b.core_class("Package");
    let walls = b.export(group, 0, "Walls");
    b.export(texture, walls, "Brick");
    b.export(texture, walls, "Stone");
    let cracked = b.export(group, walls, "Cracked");
    b.export(texture, cracked, "Crack");
    let old = b.export(group, 0, "Old");
    b.export(texture, old, "Brick");
    b.export(texture, 0, "Sky");
    b.export(sound, 0, "Boom");
    let static_mesh = b.import("Core", "Class", engine, "StaticMesh");
    b.export(static_mesh, 0, "Rock");
    let looped = b.import("Core", "Class", engine, "Loop");
    b.export(looped, 0, "Knot");
    for name in more {
        b.export(texture, 0, name);
    }
    b.write(&root.join("Textures"), "MyTex.utx");
}

fn context(class: &str, path: &[&str], partial: &str) -> Context {
    Context {
        class: class.to_string(),
        path: path.iter().map(|s| s.to_string()).collect(),
        partial: partial.to_string(),
        replace: 0..0,
    }
}

fn names(found: &Found) -> Vec<(&str, ItemKind, &str)> {
    (found.items.iter())
        .map(|i| (i.name.as_str(), i.kind, i.detail.as_str()))
        .collect()
}

fn complete(
    library: &mut Library,
    game: &TempDir,
    class: &str,
    path: &[&str],
    partial: &str,
) -> Found {
    let dir = game.path().join("Classes");
    library
        .complete(&dir, &context(class, path, partial))
        .unwrap()
}

#[test]
fn packages_on_the_games_paths() {
    let game = game();
    let mut library = Library::default();
    let found = complete(&mut library, &game, "Texture", &[], "");
    assert_eq!(
        names(&found),
        vec![
            ("Core", ItemKind::Package, "Core.u"),
            ("Engine", ItemKind::Package, "Engine.u"),
            ("MyTex", ItemKind::Package, "MyTex.utx"),
        ]
    );
    assert!(!found.incomplete);
    // Typed so far, in any case; and a class is only in a script package.
    let found = complete(&mut library, &game, "Texture", &[], "my");
    assert_eq!(
        names(&found),
        vec![("MyTex", ItemKind::Package, "MyTex.utx")]
    );
    let found = complete(&mut library, &game, "Class", &[], "");
    assert_eq!(found.items.len(), 2);
}

/// Each item's name, kind, groups and what it inserts.
fn listed(found: &Found) -> Vec<(&str, ItemKind, &str, &str)> {
    (found.items.iter())
        .map(|i| (i.name.as_str(), i.kind, i.group.as_str(), i.insert.as_str()))
        .collect()
}

#[test]
fn groups_and_the_objects_of_the_class_and_its_subclasses_below_the_path() {
    use ItemKind::{Group, Object};
    let game = game();
    let mut library = Library::default();
    // The package's own groups, then every texture in it, at any depth, by
    // name. Only a name two of them have needs its group.
    let found = complete(&mut library, &game, "Texture", &["MyTex"], "");
    assert_eq!(
        listed(&found),
        vec![
            ("Old", Group, "", "Old"),
            ("Walls", Group, "", "Walls"),
            ("Brick", Object, "Old", "Old.Brick"),
            ("Brick", Object, "Walls", "Walls.Brick"),
            ("Crack", Object, "Walls.Cracked", "Crack"),
            ("Sky", Object, "", "Sky"),
            ("Stone", Object, "Walls", "Stone"),
        ]
    );
    // The same in a group: there, `Brick` is the only one.
    let found = complete(&mut library, &game, "Texture", &["MyTex", "Walls"], "");
    assert_eq!(
        listed(&found),
        vec![
            ("Cracked", Group, "", "Cracked"),
            ("Brick", Object, "", "Brick"),
            ("Crack", Object, "Cracked", "Crack"),
            ("Stone", Object, "", "Stone"),
        ]
    );
    let found = complete(&mut library, &game, "material", &["mytex", "WALLS"], "st");
    assert_eq!(names(&found), vec![("Stone", Object, "Texture")]);
    let found = complete(&mut library, &game, "Object", &["MyTex"], "");
    let objects: Vec<_> = found.items.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(
        objects,
        vec![
            "Old", "Walls", "Boom", "Brick", "Brick", "Crack", "Rock", "Sky", "Stone"
        ]
    );
    // Through the classes the engine declares in C++ alone, and a class
    // that extends itself.
    let found = complete(&mut library, &game, "Primitive", &["MyTex"], "");
    assert_eq!(names(&found)[2..], [("Rock", Object, "StaticMesh")]);
    let found = complete(&mut library, &game, "Loop", &["MyTex"], "");
    assert_eq!(names(&found)[2..], [("Knot", Object, "Loop")]);
    let found = complete(&mut library, &game, "Sound", &["MyTex", "Walls"], "");
    assert_eq!(names(&found), vec![("Cracked", Group, "Package")]);
    // A class's own objects are classes.
    let found = complete(&mut library, &game, "class", &["Engine"], "");
    assert_eq!(
        names(&found),
        vec![
            ("Loop", Object, "Class"),
            ("Material", Object, "Class"),
            ("Sound", Object, "Class"),
            ("Texture", Object, "Class"),
        ]
    );
    // An object of a class that can't be found matches only that class.
    let found = complete(&mut library, &game, "Texture", &["Engine"], "");
    assert!(found.items.is_empty());
}

#[test]
fn what_cant_be_completed_says_why() {
    let game = game();
    let mut library = Library::default();
    let dir = game.path().join("Classes");
    let error = library
        .complete(&dir, &context("Texture", &["Nope"], ""))
        .unwrap_err();
    assert!(error.contains("no package named Nope"), "{error}");
    assert!(error.contains("(System/*.u, Textures/*.utx)"), "{error}");
    let elsewhere = tempfile::tempdir().unwrap();
    let error = library
        .complete(elsewhere.path(), &context("Texture", &[], ""))
        .unwrap_err();
    assert!(error.contains("isn't in a game"), "{error}");
}

#[test]
fn long_lists_are_incomplete() {
    let game = game();
    let many: Vec<String> = (0..LIMIT).map(|i| format!("T{i}")).collect();
    textures(
        game.path(),
        &many.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    let mut library = Library::default();
    let found = complete(&mut library, &game, "Texture", &["MyTex"], "");
    assert_eq!(found.items.len(), LIMIT);
    assert!(found.incomplete);
    // Typing more narrows it.
    let found = complete(&mut library, &game, "Texture", &["MyTex"], "T49");
    assert_eq!(found.items.len(), 11);
    assert!(!found.incomplete);
}

#[test]
fn packages_are_read_again_when_they_change() {
    let game = game();
    let mut library = Library::default();
    let in_my_tex = |library: &mut Library, game: &TempDir| {
        complete(library, game, "Texture", &["MyTex"], "")
            .items
            .len()
    };
    assert_eq!(in_my_tex(&mut library, &game), 7);
    assert_eq!(
        complete(&mut library, &game, "Texture", &[], "")
            .items
            .len(),
        3
    );

    // A build rewrites a package: its file's time changes.
    textures(game.path(), &["Moon"]);
    let later = SystemTime::now() + Duration::from_secs(10);
    let file = std::fs::File::options()
        .write(true)
        .open(game.path().join("Textures").join("MyTex.utx"))
        .unwrap();
    file.set_modified(later).unwrap();
    assert_eq!(in_my_tex(&mut library, &game), 8);

    // A new package changes its folder.
    let mut b = Builder::new();
    b.export(0, 0, "Nothing");
    b.write(&game.path().join("Textures"), "New.utx");
    // Windows opens a folder only with backup semantics (and to write its time).
    #[cfg(windows)]
    let folder = {
        let mut options = std::fs::File::options();
        options.write(true);
        std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, 0x0200_0000);
        options.open(game.path().join("Textures")).unwrap()
    };
    #[cfg(not(windows))]
    let folder = std::fs::File::open(game.path().join("Textures")).unwrap();
    folder
        .set_modified(later + Duration::from_secs(10))
        .unwrap();
    assert_eq!(
        complete(&mut library, &game, "Texture", &[], "")
            .items
            .len(),
        4
    );
}

#[test]
fn the_configurations_mod_outside_its_folder() {
    let game = game();
    let root = game.path();
    // A mod whose `System` folder adds `ModTex.utx` to the game's paths.
    let system = root.join("MyMod").join("System");
    std::fs::create_dir_all(&system).unwrap();
    std::fs::write(
        system.join("Default.ini"),
        "[Core.System]\r\n+Paths=../MyMod/System/*.utx\r\n",
    )
    .unwrap();
    let mut b = Builder::new();
    b.export(0, 0, "Nothing");
    b.write(&system, "ModTex.utx");
    let mut library = Library::default();
    let packages = |library: &mut Library| {
        let found = complete(library, &game, "Texture", &[], "");
        found
            .items
            .iter()
            .map(|i| i.name.clone())
            .collect::<Vec<_>>()
    };
    assert!(!packages(&mut library).contains(&"ModTex".to_string()));

    // The configuration builds it by default.
    std::fs::write(root.join("usagi.toml"), "[build]\nmod = \"MyMod\"\n").unwrap();
    let mut library = Library::default();
    assert!(packages(&mut library).contains(&"ModTex".to_string()));
    assert!(packages(&mut library).contains(&"Engine".to_string()));

    // In the mod's own folder, it's that mod, whatever the configuration.
    std::fs::write(root.join("usagi.toml"), "").unwrap();
    let inside = root.join("MyMod").join("Classes");
    std::fs::create_dir_all(&inside).unwrap();
    let found = Library::default()
        .complete(&inside, &context("Texture", &[], "Mod"))
        .unwrap();
    assert_eq!(found.items.len(), 1);

    // One that names a mod that isn't there is the game.
    std::fs::write(root.join("usagi.toml"), "[build]\nmod = \"Nope\"\n").unwrap();
    let mut library = Library::default();
    assert!(packages(&mut library).contains(&"Engine".to_string()));
}

#[test]
fn search_paths_read_as_the_ini_writes_them() {
    let root = Path::new("/game");
    let system = root.join("System");
    assert_eq!(
        search_path(root, &system.join("..").join("Textures"), ".utx"),
        "Textures/*.utx"
    );
    assert_eq!(search_path(root, &system, ".u"), "System/*.u");
    // Outside the game's folder, the whole path.
    let outside = search_path(root, Path::new("/other/Maps"), ".rom");
    assert_eq!(
        outside,
        format!("{}/*.rom", Path::new("/other/Maps").display())
    );
}
