//! `usagi build --compiler=usagi` with no `<Mod>.ini` yet, and the `.ucl`
//! files it writes.

/// The package builder `usagi-pkg`'s tests use.
#[path = "../../usagi-pkg/tests/common/mod.rs"]
mod common;

use std::fs;
use std::path::Path;

use assert_cmd::Command;
use common::builder::*;
use usagi_pkg::PropertyKind;

/// A game with `Core.u` and an `Engine.u` that has `Mutator`, and a mod
/// whose package `Mine` has one.
fn game() -> tempfile::TempDir {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    let system = root.join("System");
    fs::create_dir_all(&system).unwrap();
    let mut b = Builder::new();
    b.class("Object", 0, 0, Vec::new());
    b.write(&system, "Core.u");
    let mut b = Builder::new();
    let core = b.package("Core");
    let object = b.import("Core", "Class", core, "Object");
    let mutator = b.export(0, 0, "Mutator");
    let mut next = 0;
    for name in [
        "ConfigMenuClassName",
        "GroupName",
        "IconMaterialName",
        "FriendlyName",
        "Description",
    ] {
        next = b.property(mutator, name, PropertyKind::Str, 1, 0, next);
    }
    b.set_class(mutator, object, next, Vec::new());
    b.write(&system, "Engine.u");
    let write = |path: &str, text: &str| {
        let path = path.split('/').fold(root.to_path_buf(), |p, s| p.join(s));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    let ini = "[Engine.Engine]\nProduct=Game\n[Core.System]\nCacheRecordPath=../System/*.ucl\n\
               Paths=../System/*.u\n[Editor.EditorEngine]\nEditPackages=Core\nEditPackages=Engine\n";
    write("System/Default.ini", ini);
    write("System/DefUser.ini", "[User]\nName=Player\n");
    write(
        "Mod/System/Default.ini",
        "[Core.System]\n-CacheRecordPath=../System/*.ucl\n\
         +CacheRecordPath=../Mod/System/*.ucl\n+CacheRecordPath=../System/*.ucl\n\
         +Paths=../Mod/System/*.u\n[Editor.EditorEngine]\n+EditPackages=Mine\n",
    );
    write("Mod/System/DefUser.ini", "[User]\nName=Modder\n");
    write("Mine/Classes/MyMutator.uc", &source("Mine"));
    dir
}

fn source(name: &str) -> String {
    format!(
        "class MyMutator extends Mutator;\n\ndefaultproperties\n{{\n    FriendlyName=\"{name}\"\n}}\n"
    )
}

fn record(name: &str) -> String {
    format!(
        "Mutator=(ClassName=Mine.MyMutator,FriendlyName=Mine.MyMutator.FriendlyName,\
         Description=Mine.MyMutator.Description,FriendlyName=Mine.MyMutator.FriendlyName,\
         FallbackName=\"{name}\",FallbackDesc=\"{name}\")"
    )
}

/// Builds the mod with usagi's compiler: the exit code and the output.
fn build(root: &Path, args: &[&str]) -> (i32, String) {
    let output = Command::cargo_bin("usagi")
        .unwrap()
        .current_dir(root)
        .args(["build", "--color", "never", "--mod", "Mod"])
        .args(["--compiler", "usagi", "--no-cache"])
        .args(args)
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&output.stdout).to_string()
        + &String::from_utf8_lossy(&output.stderr);
    (output.status.code().unwrap(), out)
}

#[test]
fn a_mods_first_build_makes_its_configuration_and_records() {
    let dir = game();
    let root = dir.path();
    let system = root.join("Mod").join("System");
    let (code, out) = build(root, &["--verbose"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("Making Mod.ini from the game's Default.ini"),
        "{out}"
    );
    assert_eq!(
        fs::read_to_string(system.join("Mod.ini")).unwrap(),
        "[Engine.Engine]\r\nProduct=Game\r\n\r\n\
         [Core.System]\r\nPaths=../System/*.u\r\nCacheRecordPath=../Mod/System/*.ucl\r\n\
         CacheRecordPath=../System/*.ucl\r\nPaths=../Mod/System/*.u\r\n\r\n\
         [Editor.EditorEngine]\r\nEditPackages=Core\r\nEditPackages=Engine\r\n\
         EditPackages=Mine\r\n\r\n"
    );
    assert_eq!(
        fs::read_to_string(system.join("ModUser.ini")).unwrap(),
        "[User]\r\nName=Modder\r\n\r\n"
    );
    assert!(
        out.contains("Mutator exported successfully: Mine.MyMutator"),
        "{out}"
    );
    let ucl = system.join("Mine.ucl");
    assert_eq!(fs::read_to_string(&ucl).unwrap(), record("Mine"));
    assert!(system.join("Mine.u").is_file());

    // Built again, the class's record is replaced and the others kept.
    let other = "Mutator=(ClassName=Mine.Gone,X=1)";
    fs::write(&ucl, format!("{other}\r\n{}", record("Mine"))).unwrap();
    let class = root.join("Mine").join("Classes").join("MyMutator.uc");
    fs::write(&class, source("New")).unwrap();
    let (code, out) = build(root, &[]);
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("Making"), "{out}");
    assert!(!out.contains("exported successfully"), "{out}");
    assert_eq!(
        fs::read_to_string(&ucl).unwrap(),
        format!("{other}\r\n{}", record("New"))
    );

    // A file that's in a later folder only is the one updated.
    let moved = root.join("System").join("Mine.ucl");
    fs::rename(&ucl, &moved).unwrap();
    fs::write(&class, source("Moved")).unwrap();
    let (code, out) = build(root, &[]);
    assert_eq!(code, 0, "{out}");
    assert!(!ucl.exists());
    assert!(fs::read_to_string(&moved).unwrap().contains("\"Moved\""));
}

#[test]
fn a_mods_configuration_starts_from_the_games_own() {
    let dir = game();
    let root = dir.path();
    let system = root.join("System");
    let default = fs::read_to_string(system.join("Default.ini")).unwrap();
    fs::write(system.join("Game.ini"), format!("{default}[Mine]\nSet=1\n")).unwrap();
    fs::write(system.join("User.ini"), "[User]\nSet=1\n").unwrap();
    let (code, out) = build(root, &[]);
    assert_eq!(code, 0, "{out}");
    let read = |name: &str| fs::read_to_string(root.join("Mod").join("System").join(name)).unwrap();
    assert!(read("Mod.ini").contains("[Mine]\r\nSet=1\r\n"));
    assert_eq!(
        read("ModUser.ini"),
        "[User]\r\nSet=1\r\nName=Modder\r\n\r\n"
    );
}

#[test]
fn without_the_games_default_ini_a_mods_configuration_is_kept() {
    let dir = game();
    let root = dir.path();
    let default = root.join("System").join("Default.ini");
    let kept = fs::read(&default).unwrap();
    // There's none to keep, and none can be made.
    fs::remove_file(&default).unwrap();
    let (code, out) = build(root, &[]);
    assert_eq!(code, 2, "{out}");
    assert!(
        out.contains("Mod.ini can't be made: there's no Default.ini in"),
        "{out}"
    );
    fs::write(&default, kept).unwrap();
    assert_eq!(build(root, &[]).0, 0);
    fs::remove_file(&default).unwrap();
    let (_, out) = build(root, &["--clean"]);
    assert!(out.contains("Not updating"), "{out}");
    assert!(root.join("Mod").join("System").join("Mod.ini").is_file());
}

#[test]
fn records_that_cant_be_written_are_a_warning() {
    let dir = game();
    let root = dir.path();
    // A folder in the file's place.
    fs::create_dir_all(root.join("Mod").join("System").join("Mine.ucl")).unwrap();
    let (code, out) = build(root, &[]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Mine: warning: no cache records: "), "{out}");
}

#[test]
fn records_go_to_the_games_system_folder_if_no_other_is_set() {
    let dir = game();
    let root = dir.path();
    let path = root.join("Mod").join("System").join("Default.ini");
    let ini = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        ini.replace("+CacheRecordPath", ";").replace("[User]", ""),
    )
    .unwrap();
    let (code, out) = build(root, &[]);
    assert_eq!(code, 0, "{out}");
    let ucl = root.join("System").join("Mine.ucl");
    assert_eq!(fs::read_to_string(ucl).unwrap(), record("Mine"));
}
