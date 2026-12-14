//! `usagi pkg obj --code`, and code in `usagi pkg diff`.

/// The package builder `usagi-pkg`'s tests use.
#[path = "../../usagi-pkg/tests/common/mod.rs"]
mod common;

use std::fs;
use std::path::Path;

use assert_cmd::Command;
use common::builder::*;
use predicates::prelude::*;
use tempfile::TempDir;
use usagi_pkg::archive::NameRef;
use usagi_pkg::script::{Call, Expr, Label};
use usagi_pkg::{Enum, Field, Function, ObjectRef, PropertyKind, State};

fn usagi(dir: &Path) -> Command {
    let mut command = Command::cargo_bin("usagi").unwrap();
    command.current_dir(dir).env_remove("NO_COLOR");
    command
}

const FUNC_NATIVE: u32 = 0x400;
const FUNC_OPERATOR: u32 = 0x1000;

/// `MyPkg`: class `C`, with a variable `P`, a function `F` with a local
/// `L`, whose code returns `value`, with `flags`, at `line`; a state
/// `Idle`, with the label `Begin`; and an enum `E`, which has no code. It
/// imports `Base`, whose `Object` declares the operator `<` (native 150).
fn my_package(value: i32, flags: u32, line: i32) -> Vec<u8> {
    my_package_with(value, flags, line, "L")
}

/// [`my_package`], with the local spelled `local`.
fn my_package_with(value: i32, flags: u32, line: i32, local: &str) -> Vec<u8> {
    let mut b = Builder::new();
    b.package("Base");
    let class = b.export(0, 0, "C");
    let p = b.property(class, "P", PropertyKind::Int, 1, 0, 0);
    let f = b.function_with_code(class, "F", vec![]);
    let l = b.property(f, local, PropertyKind::Int, 1, 0, 0);
    let mut structure = b.structure("F", 0, l);
    structure.line = line;
    structure.text_pos = 100;
    structure.field.next = ObjectRef::from_raw(p);
    structure.script.exprs = vec![
        // 0: L = 0 < 1  (1 + 5 + 1 + 1 + 1 + 1 = 10 bytes)
        Expr::Let {
            variable: Box::new(Expr::LocalVariable(ob(l))),
            value: Box::new(Expr::Native {
                index: 150,
                call: Call {
                    args: vec![Expr::IntZero, Expr::IntOne],
                    debug_info: None,
                },
            }),
        },
        // 10: if (!L) goto 19  (4 bytes)
        Expr::JumpIfNot {
            offset: 19,
            condition: Box::new(Expr::BoolVariable),
        },
        // 14: the variable `EX_BoolVariable` reads, `L` (5 bytes), which
        // `SerializeExpr` reads as the next statement.
        Expr::LocalVariable(ob(l)),
        // 19: assert(false), its line 7
        Expr::Assert {
            line: 7,
            condition: Box::new(Expr::False),
        },
        // 23: return value
        Expr::Return(Box::new(Expr::IntConst(value))),
        Expr::EndOfScript,
    ];
    b.set_function(
        f,
        Function {
            structure,
            flags,
            ..Function::default()
        },
    );
    let begin = NameRef(b.name("Begin"));
    let idle = b.state_with_code(class, "Idle", vec![]);
    let mut state = b.structure("Idle", 0, 0);
    state.field.next = ObjectRef::from_raw(f);
    state.script.exprs = vec![
        Expr::Stop,
        Expr::Nothing,
        Expr::Nothing,
        Expr::LabelTable(vec![
            Label {
                name: begin,
                offset: 0,
            },
            Label {
                name: NameRef(0),
                offset: 0,
            },
        ]),
    ];
    let data = [
        vec![0],
        b.saved(State {
            structure: state,
            label_table_offset: 3,
            ..State::default()
        }),
    ]
    .concat();
    b.set_data(idle, data);
    let enum_class = b.core_class("Enum");
    let e = b.export(enum_class, class, "E");
    let data = [
        vec![0],
        b.saved(Enum {
            field: Field::default(),
            names: vec![],
        }),
    ]
    .concat();
    b.set_data(e, data);
    b.set_class(class, 0, idle, vec![]);
    b.bytes()
}

/// A game: `System/Default.ini`, `System/Base.u` and `System/MyPkg.u`.
fn game() -> TempDir {
    let dir = TempDir::new().unwrap();
    let system = dir.path().join("System");
    fs::create_dir_all(&system).unwrap();
    fs::write(system.join("Default.ini"), "[Core.System]\nPaths=*.u\n").unwrap();
    let mut b = Builder::new();
    let object = b.export(0, 0, "Object");
    let less = b.function(
        object,
        "Less_IntInt",
        "<",
        0,
        0,
        FUNC_NATIVE | FUNC_OPERATOR,
        150,
        24,
    );
    b.set_class(object, 0, less, vec![]);
    b.write(&system, "Base.u");
    fs::write(system.join("MyPkg.u"), my_package(1, 0, 10)).unwrap();
    dir
}

fn pkg_obj(dir: &Path, args: &[&str]) -> assert_cmd::assert::Assert {
    usagi(dir)
        .args(["pkg", "obj", "System/MyPkg.u", "--color", "never", "--code"])
        .args(args)
        .assert()
}

const F_CODE: &str = "\
// Function'MyPkg.C.F'
0000      Let (LocalVariable L, Native 150 Base.Object.Less_IntInt [<] (IntZero, IntOne))
000A      JumpIfNot L1 (BoolVariable (LocalVariable L))
0013  L1: Assert (False)
0017      Return (IntConst 1)
001D      EndOfScript
";

#[test]
fn pkg_obj_code() {
    let dir = game();
    pkg_obj(dir.path(), &["MyPkg.C.F"]).code(0).stdout(F_CODE);
}

#[test]
fn pkg_obj_code_of_a_class_and_every_object() {
    let dir = game();
    let headers = |args: &[&str]| -> Vec<String> {
        let out = pkg_obj(dir.path(), args)
            .code(0)
            .get_output()
            .stdout
            .clone();
        String::from_utf8(out)
            .unwrap()
            .lines()
            .filter(|l| l.starts_with("// "))
            .map(str::to_string)
            .collect()
    };
    let all = [
        "// Class'MyPkg.C'",
        "// Function'MyPkg.C.F'",
        "// State'MyPkg.C.Idle'",
    ];
    assert_eq!(headers(&["MyPkg.C"]), all);
    assert_eq!(headers(&[]), all);
    // A pattern matches what has no code too, which is left out.
    assert_eq!(headers(&["MyPkg.C.*"]), all[1..]);
    assert_eq!(headers(&["MyPkg.C", "--class", "Function"]), all[1..2]);
    pkg_obj(dir.path(), &["MyPkg.C.Idle"]).code(0).stdout(
        "\
// State'MyPkg.C.Idle'
0000  Begin: Stop
0001         Nothing
0002         Nothing
0003         LabelTable Begin
",
    );
}

#[test]
fn pkg_obj_code_positions() {
    let dir = game();
    pkg_obj(dir.path(), &["MyPkg.C.F", "--positions"])
        .code(0)
        .stdout(predicate::str::contains(
            "// Function'MyPkg.C.F' (line 10, text pos 100)\n",
        ))
        .stdout(predicate::str::contains(
            "0013  L1: Assert line 7 (False)\n",
        ));
    // Only with --code.
    usagi(dir.path())
        .args(["pkg", "obj", "System/MyPkg.u", "--positions"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("--code"));
}

#[test]
fn pkg_obj_code_color() {
    let dir = game();
    usagi(dir.path())
        .args([
            "pkg",
            "obj",
            "System/MyPkg.u",
            "--code",
            "MyPkg.C.F",
            "--color",
            "always",
        ])
        .assert()
        .code(0)
        .stdout(predicate::str::contains(
            "\x1b[1m// Function'MyPkg.C.F'\x1b[0m",
        ))
        .stdout(predicate::str::contains("\x1b[2m0000\x1b[0m"))
        // A jump and where it goes; a variable and its name.
        .stdout(predicate::str::contains(
            "\x1b[35mJumpIfNot\x1b[0m \x1b[33mL1\x1b[0m\x1b[2m (\x1b[0m\x1b[36mBoolVariable\x1b[0m\x1b[2m (\x1b[0m\x1b[36mLocalVariable\x1b[0m L\x1b[2m))\x1b[0m\n",
        ))
        // A label, padded; a native call, its function and its symbol; a
        // constant.
        .stdout(predicate::str::contains(
            "\x1b[34mNative\x1b[0m 150 \x1b[94mBase.Object.Less_IntInt\x1b[0m \x1b[1m[<]\x1b[0m\x1b[2m (\x1b[0m\x1b[32mIntZero\x1b[0m",
        ))
        .stdout(predicate::str::contains(
            "\x1b[2m0013\x1b[0m  \x1b[1;33mL1:\x1b[0m \x1b[35mAssert\x1b[0m",
        ))
        .stdout(predicate::str::contains(
            "\x1b[2m001D\x1b[0m      \x1b[2mEndOfScript\x1b[0m",
        ));
}

#[test]
fn pkg_obj_code_json() {
    let dir = game();
    let out = pkg_obj(
        dir.path(),
        &["MyPkg.C.F", "--format", "json", "--positions"],
    )
    .code(0)
    .get_output()
    .stdout
    .clone();
    let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let f = &json[0];
    assert_eq!(f["reference"], "Function'MyPkg.C.F'");
    assert_eq!(
        (f["line"].as_i64(), f["text_pos"].as_i64()),
        (Some(10), Some(100))
    );
    let code = f["code"].as_array().unwrap();
    assert_eq!(code[0]["op"], "Let");
    let variable = &code[0]["children"][0];
    assert_eq!(variable["role"], "variable");
    assert_eq!(variable["object"], "MyPkg.C.F.L");
    let native = &code[0]["children"][1];
    assert_eq!(native["op"], "Native 150");
    assert_eq!(native["note"], "Base.Object.Less_IntInt [<]");
    assert_eq!(native["children"][1]["role"], "arg 2");
    assert_eq!(code[1]["jump"], 19);
    assert_eq!(code[2]["label"], "L1");
    // Without --positions, no lines.
    let out = pkg_obj(dir.path(), &["MyPkg.C.F", "--format", "json"])
        .code(0)
        .get_output()
        .stdout
        .clone();
    let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert!(json[0].get("line").is_none());
}

#[test]
fn pkg_obj_code_errors() {
    let dir = game();
    pkg_obj(dir.path(), &["--format", "t3d"])
        .code(2)
        .stderr("usagi: --code only works with --format text or json\n");
    pkg_obj(dir.path(), &["--property", "P"])
        .code(2)
        .stderr("usagi: --code doesn't work with --raw or --property\n");
    pkg_obj(dir.path(), &["--raw"])
        .code(2)
        .stderr("usagi: --code doesn't work with --raw or --property\n");
    pkg_obj(dir.path(), &["MyPkg.C.E"])
        .code(2)
        .stderr("usagi: Enum'MyPkg.C.E' has no code: only classes, states and functions have\n");
    pkg_obj(dir.path(), &["MyPkg.Nothing"])
        .code(2)
        .stderr(predicate::str::contains("isn't in"));
    // A function that can't be read: the others are shown.
    let mut b = Builder::new();
    let class = b.export(0, 0, "C");
    let f = b.function_with_code(class, "F", vec![]);
    b.set_data(f, vec![0, 0]);
    b.set_class(class, 0, f, vec![]);
    b.write(&dir.path().join("System"), "Broken.u");
    usagi(dir.path())
        .args(["pkg", "obj", "System/Broken.u", "--code"])
        .assert()
        .code(1)
        .stdout("// Class'Broken.C'\n")
        .stderr(predicate::str::contains("Function'Broken.C.F'"));
}

fn pkg_diff(dir: &Path, args: &[&str]) -> assert_cmd::assert::Assert {
    usagi(dir)
        .args([
            "pkg",
            "diff",
            "old/MyPkg.u",
            "System/MyPkg.u",
            "--color",
            "never",
            "--object",
            "MyPkg.C.F",
        ])
        .args(args)
        .assert()
}

/// The game, with an older `MyPkg` in `old`: `F` returned 2, had other
/// flags and was on another line.
fn diff_game() -> TempDir {
    let dir = game();
    fs::create_dir(dir.path().join("old")).unwrap();
    fs::write(dir.path().join("old/MyPkg.u"), my_package(2, 1, 20)).unwrap();
    dir
}

#[test]
fn pkg_diff_code_text() {
    let dir = diff_game();
    pkg_diff(dir.path(), &[]).code(0).stdout(
        "\
--- old/MyPkg.u
+++ System/MyPkg.u
Exports
  ~ Function'MyPkg.C.F'
      ~ FunctionFlags=0x00000001 -> 0x00000000
      @@ -1,5 +1,5 @@
       Let (LocalVariable L, Native 150 Base.Object.Less_IntInt [<] (IntZero, IntOne))
       JumpIfNot L1 (BoolVariable (LocalVariable L))
       L1: Assert (False)
      -Return (IntConst 2)
      +Return (IntConst 1)
       EndOfScript
",
    );
    pkg_diff(dir.path(), &["--positions"])
        .code(0)
        .stdout(predicate::str::contains("      ~ Line=20 -> 10\n"));
    usagi(dir.path())
        .args([
            "pkg",
            "diff",
            "old/MyPkg.u",
            "System/MyPkg.u",
            "--color",
            "always",
        ])
        .args(["--object", "MyPkg.C.F"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("\x1b[36m@@ -1,5 +1,5 @@\x1b[0m"))
        .stdout(predicate::str::contains(
            "\x1b[31m-\x1b[0mReturn (IntConst 2)",
        ));
}

#[test]
fn pkg_diff_code_concise() {
    let dir = diff_game();
    pkg_diff(dir.path(), &["--format", "concise"])
        .code(0)
        .stdout(
            "\
~ Function'MyPkg.C.F' FunctionFlags=0x00000001 -> 0x00000000
- Function'MyPkg.C.F' Code: Return (IntConst 2)
+ Function'MyPkg.C.F' Code: Return (IntConst 1)
",
        );
}

#[test]
fn pkg_diff_code_json() {
    let dir = diff_game();
    let out = pkg_diff(dir.path(), &["--format", "json"])
        .code(0)
        .get_output()
        .stdout
        .clone();
    let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let f = &json["exports"][0];
    assert_eq!(
        f["declaration"],
        serde_json::json!([{ "name": "FunctionFlags", "old": "0x00000001", "new": "0x00000000" }])
    );
    assert_eq!(f["code"]["old"][3], "Return (IntConst 2)");
    assert_eq!(f["code"]["new"][3], "Return (IntConst 1)");
    // Natives by their names.
    assert_eq!(
        f["code"]["new"][0],
        "Let (LocalVariable L, Native 150 Base.Object.Less_IntInt [<] (IntZero, IntOne))"
    );
}

#[test]
fn pkg_diff_code_removed_and_added_lines() {
    // Code that's only in one: every line is added.
    let dir = game();
    fs::create_dir(dir.path().join("old")).unwrap();
    let mut b = Builder::new();
    let class = b.export(0, 0, "C");
    let f = b.function_with_code(class, "F", vec![]);
    b.set_class(class, 0, f, vec![]);
    fs::write(dir.path().join("old/MyPkg.u"), b.bytes()).unwrap();
    pkg_diff(dir.path(), &["--format", "concise"])
        .code(0)
        .stdout(predicate::str::contains(
            "+ Function'MyPkg.C.F' Code: EndOfScript\n",
        ));
}

#[test]
fn pkg_diff_names_in_any_case() {
    // The local spelled `l` in the old package: the same, unless asked to
    // match the case.
    let dir = game();
    fs::create_dir(dir.path().join("old")).unwrap();
    fs::write(
        dir.path().join("old/MyPkg.u"),
        my_package_with(1, 0, 10, "l"),
    )
    .unwrap();
    pkg_diff(dir.path(), &["--exit-code"]).code(0).stdout("");
    pkg_diff(dir.path(), &["--match-case", "--format", "concise"])
        .code(0)
        .stdout(predicate::str::contains(
            "- Function'MyPkg.C.F' Code: Let (LocalVariable l, ",
        ))
        .stdout(predicate::str::contains(
            "+ Function'MyPkg.C.F' Code: Let (LocalVariable L, ",
        ));
}
