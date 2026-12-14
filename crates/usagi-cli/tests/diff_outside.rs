//! `usagi pkg diff` of a package in a game and a copy outside it, such as
//! one a compiler wrote elsewhere: both are read with the game's
//! declarations.

/// The package builder `usagi-pkg`'s tests use.
#[path = "../../usagi-pkg/tests/common/mod.rs"]
mod common;

use std::fs;
use std::path::Path;

use assert_cmd::Command;
use common::builder::*;
use common::index;
use predicates::prelude::*;
use tempfile::TempDir;
use usagi_pkg::PropertyKind;

fn usagi(dir: &Path) -> Command {
    let mut command = Command::cargo_bin("usagi").unwrap();
    command.current_dir(dir).env_remove("NO_COLOR");
    command
}

/// A game with `System/Base.u`, whose class `Object` declares `var
/// array<int> Ids`, and `System/MyPkg.u`, whose class `C` extends it with
/// `Ids=(11,22)`; and a copy of `MyPkg.u` in another folder, which isn't
/// in a game. Reading `Ids` takes its declaration, in `Base`: without it,
/// an array's elements can't be told apart.
fn game() -> (TempDir, TempDir) {
    let dir = TempDir::new().unwrap();
    let elsewhere = TempDir::new().unwrap();
    let system = dir.path().join("System");
    fs::create_dir_all(&system).unwrap();
    fs::write(system.join("Default.ini"), "[Core.System]\nPaths=*.u\n").unwrap();
    let mut b = Builder::new();
    let object = b.export(0, 0, "Object");
    let inner = b.property(object, "IdsInner", PropertyKind::Int, 1, 0, 0);
    let ids = b.property(
        object,
        "Ids",
        PropertyKind::Array { inner: ob(inner) },
        1,
        0,
        0,
    );
    b.set_class(object, 0, ids, vec![]);
    b.write(&system, "Base.u");
    let mut b = Builder::new();
    let base = b.package("Base");
    let object = b.import("Core", "Class", base, "Object");
    let class = b.export(0, 0, "C");
    let defaults = b.simple("Ids", ARRAY, &[index(2), ints(&[11, 22])].concat());
    b.set_class(class, object, 0, defaults);
    let bytes = b.bytes();
    fs::write(system.join("MyPkg.u"), &bytes).unwrap();
    fs::write(elsewhere.path().join("MyPkg.u"), &bytes).unwrap();
    (dir, elsewhere)
}

#[test]
fn a_package_outside_a_game_is_read_with_the_others_game() {
    let (dir, elsewhere) = game();
    let copy = elsewhere.path().join("MyPkg.u");
    let copy = copy.to_str().unwrap();
    for (old, new) in [("System/MyPkg.u", copy), (copy, "System/MyPkg.u")] {
        usagi(dir.path())
            .args(["pkg", "diff", old, new, "--exit-code"])
            .assert()
            .code(0)
            .stdout("");
    }
    // Each is read with the declarations: `pkg obj` reads the copy alone,
    // by its tags, which can't tell the elements apart.
    usagi(dir.path())
        .args(["pkg", "obj", copy, "MyPkg.C"])
        .assert()
        .stdout(predicate::str::contains("<2 elements, 8 bytes>"));
    usagi(dir.path())
        .args(["pkg", "obj", "System/MyPkg.u", "MyPkg.C"])
        .assert()
        .stdout(predicate::str::contains("Ids=(11,22)"));
}
