//! S025: object references that several objects in the game's packages
//! match.

/// The package builder `usagi-pkg`'s tests use.
#[path = "../../usagi-pkg/tests/common/mod.rs"]
mod common;

use std::fs;

use assert_cmd::Command;
use common::builder::*;

/// A game whose `Snd.u` has a sound `Fire` in two groups, and a class
/// `A` that refers to `Sound'Snd.Fire'` and `Sound'Snd.Tank1.Fire'`.
fn game() -> tempfile::TempDir {
    let dir = tempfile::TempDir::new().unwrap();
    let system = dir.path().join("System");
    fs::create_dir_all(&system).unwrap();
    fs::write(system.join("Default.ini"), "[Core.System]\nPaths=*.u\n").unwrap();
    let mut b = Builder::new();
    let engine = b.package("Engine");
    let sound = b.import("Core", "Class", engine, "Sound");
    let package = b.core_class("Package");
    for group in ["Tank1", "Tank2"] {
        let group = b.export(package, 0, group);
        let fire = b.export(sound, group, "Fire");
        b.set_data(fire, vec![0]);
    }
    b.write(&system, "Snd.u");
    let classes = dir.path().join("Mod").join("Classes");
    fs::create_dir_all(&classes).unwrap();
    fs::write(
        classes.join("A.uc"),
        "class A extends Object;\n\
         var Sound S, T;\n\
         defaultproperties\n\
         {\n\
         \x20   S=Sound'Snd.Fire'\n\
         \x20   T=Sound'Snd.Tank1.Fire'\n\
         }\n",
    )
    .unwrap();
    dir
}

#[test]
fn lint_reports_a_reference_that_several_objects_match() {
    let dir = game();
    let output = Command::cargo_bin("usagi")
        .unwrap()
        .current_dir(dir.path())
        .args([
            "lint",
            "--no-config",
            "--select",
            "S025",
            "--format",
            "concise",
            "Mod",
        ])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout).replace('\\', "/");
    assert_eq!(
        stdout,
        "Mod/Classes/A.uc:5:13: S025 `Sound'Snd.Fire'` matches 2 objects \
         (Snd.Tank1.Fire, Snd.Tank2.Fire), and UCC takes whichever it loaded last: \
         write the full path of the one meant\n",
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
