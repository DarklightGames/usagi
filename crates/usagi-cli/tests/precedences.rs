//! Expressions are grouped by the operators of the game's compiled `Object`.

/// The package builder `usagi-pkg`'s tests use.
#[path = "../../usagi-pkg/tests/common/mod.rs"]
mod common;

use std::fs;
use std::path::Path;

use assert_cmd::Command;
use common::builder::*;
use tempfile::TempDir;
use usagi_pkg::{Class, PropertyKind, State};

const CPF_PARM: u32 = 0x80;
const CPF_RETURN_PARM: u32 = 0x400;
const FUNC_OPERATOR: u32 = 0x1000;

/// `A -= B $ C`: `-=` binds more tightly than `$` (34 and 40) in UT2004,
/// as `(A -= B) $ C`.
const SOURCE: &str = "class Foo extends Object;\nfunction F() { A -= B $ C; }\n";

fn usagi(dir: &Path) -> Command {
    let mut command = Command::cargo_bin("usagi").unwrap();
    command.current_dir(dir).env_remove("NO_COLOR");
    command
}

/// An operator of `outer` with two ints and an int back, at `precedence`.
fn operator(
    b: &mut Builder,
    outer: i32,
    signature: &str,
    symbol: &str,
    precedence: u8,
    next: i32,
) -> i32 {
    let ret = b.property(
        outer,
        "ReturnValue",
        PropertyKind::Int,
        1,
        CPF_PARM | CPF_RETURN_PARM,
        0,
    );
    let second = b.property(outer, "B", PropertyKind::Int, 1, CPF_PARM, ret);
    let first = b.property(outer, "A", PropertyKind::Int, 1, CPF_PARM, second);
    b.function(
        outer,
        signature,
        symbol,
        first,
        next,
        FUNC_OPERATOR,
        0,
        precedence,
    )
}

/// A game whose `Core.Object` declares `$` at `concat` and `-=` at 34.
fn game(concat: u8) -> TempDir {
    let dir = TempDir::new().unwrap();
    fs::create_dir_all(dir.path().join("System")).unwrap();
    fs::write(
        dir.path().join("System/Default.ini"),
        "[Core.System]\nPaths=../System/*.u\n",
    )
    .unwrap();
    let mut b = Builder::new();
    let object = b.export(0, 0, "Object");
    let minus = operator(&mut b, object, "SubtractEqual_IntInt", "-=", 34, 0);
    let dollar = operator(&mut b, object, "Concat_IntInt", "$", concat, minus);
    let name = "Object".to_string();
    let structure = b.structure(&name, 0, dollar);
    let mut data = b.saved(Class {
        state: State {
            structure,
            ..State::default()
        },
        ..Class::default()
    });
    data.push(0);
    b.set_data(object, data);
    b.write(&dir.path().join("System"), "Core.u");
    fs::create_dir_all(dir.path().join("Classes")).unwrap();
    fs::write(dir.path().join("Classes/Foo.uc"), SOURCE).unwrap();
    dir
}

/// The AST of the file, on one line.
fn ast(dir: &Path) -> String {
    let output = usagi(dir)
        .args(["parse", "--ast", "--no-config"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output);
    String::from_utf8(output.stdout)
        .unwrap()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether `-=` is the outer operator, with the `$` inside it.
fn dollar_is_inside(ast: &str) -> bool {
    let at = ast.find("SubtractAssign").expect("a `-=`");
    ast[at..].contains("DyadicExpression") && ast[at..].contains("Concatenate")
}

#[test]
fn a_game_groups_by_its_objects_operators() {
    // UT2004's: `$` at 40, looser than `-=`: `(A -= B) $ C`.
    assert!(!dollar_is_inside(&ast(game(40).path())));
    // A game whose `$` is at 30, tighter than `-=` (34): `A -= (B $ C)`.
    assert!(dollar_is_inside(&ast(game(30).path())));
}

#[test]
fn without_a_game_the_stock_precedences_group() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("Foo.uc"), SOURCE).unwrap();
    assert!(!dollar_is_inside(&ast(dir.path())));
}
