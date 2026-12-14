//! Disassembling bytecode: each token as text, tokens read as the engine
//! runs them, labels, and native functions found by their numbers.

mod common;

use std::collections::HashMap;

use common::builder::*;
use tempfile::TempDir;
use usagi_pkg::archive::NameRef;
use usagi_pkg::disasm::{self, Kind, Listing, NativeFunction, Natives, Options, Part, Target};
use usagi_pkg::script::{Call, Context, Expr, Label, Script};
use usagi_pkg::{ObjectRef, Package, Packages, PropertyKind, SearchPath};

/// `Pkg`: class `C` with a variable `P`, and a function `F` with a local
/// `L`; an import of `Core.Object`; and names for labels.
struct Fixture {
    package: Package,
    /// `F`, by export index.
    f: usize,
    p: ObjectRef,
    l: ObjectRef,
    c: ObjectRef,
    f_ref: ObjectRef,
    object: ObjectRef,
    foo: NameRef,
    begin: NameRef,
    other: NameRef,
    bar: NameRef,
    none: NameRef,
}

fn fixture() -> Fixture {
    let mut b = Builder::new();
    let core = b.package("Core");
    let object = b.import("Core", "Class", core, "Object");
    let class = b.export(0, 0, "C");
    let p = b.property(class, "P", PropertyKind::Int, 1, 0, 0);
    let f = b.function_with_code(class, "F", vec![]);
    let l = b.property(f, "L", PropertyKind::Int, 1, 0, 0);
    b.set_class(class, 0, p, vec![]);
    let foo = NameRef(b.name("Foo"));
    let begin = NameRef(b.name("Begin"));
    let other = NameRef(b.name("Other"));
    let bar = NameRef(b.name("Bar"));
    let mut package = Package::from_bytes(&b.bytes()).unwrap();
    package.name = "Pkg".to_string();
    Fixture {
        package,
        f: f as usize - 1,
        p: ob(p),
        l: ob(l),
        c: ob(class),
        f_ref: ob(f),
        object: ob(object),
        foo,
        begin,
        other,
        bar,
        none: NameRef(0),
    }
}

fn natives() -> HashMap<u16, Vec<NativeFunction>> {
    let function = |path: &str, symbol: Option<&str>| NativeFunction {
        path: path.to_string(),
        symbol: symbol.map(str::to_string),
    };
    HashMap::from([
        (150, vec![function("Core.Object.Less_IntInt", Some("<"))]),
        (231, vec![function("Core.Object.Log", None)]),
        (300, vec![function("A.B.F", None), function("C.D.F", None)]),
    ])
}

fn listing(fx: &Fixture, exprs: Vec<Expr>, options: Options) -> Listing {
    let script = Script { size: 0, exprs };
    disasm::disassemble(&fx.package, Some(fx.f), &script, &natives(), options).unwrap()
}

fn lines(fx: &Fixture, exprs: Vec<Expr>, options: Options) -> Vec<String> {
    listing(fx, exprs, options).lines()
}

fn b(expr: Expr) -> Box<Expr> {
    Box::new(expr)
}

fn call(args: Vec<Expr>) -> Call {
    Call {
        args,
        debug_info: None,
    }
}

fn debug(version: i32) -> Expr {
    Expr::DebugInfo {
        version,
        line: 1,
        pos: 2,
        opcode: 3,
    }
}

/// Each token, alone or with its operands, and how it's written.
fn every_token(fx: &Fixture) -> Vec<(Vec<Expr>, &'static str)> {
    let local = || Expr::LocalVariable(fx.l);
    let context = |object: Expr, expr: Expr| Context {
        object: b(object),
        skip: 2,
        size: 1,
        expr: b(expr),
    };
    vec![
        (vec![local()], "LocalVariable L"),
        (
            vec![Expr::InstanceVariable(fx.p)],
            "InstanceVariable Pkg.C.P",
        ),
        (vec![Expr::DefaultVariable(fx.p)], "DefaultVariable Pkg.C.P"),
        (vec![Expr::NativeParm(fx.l)], "NativeParm L"),
        (
            vec![Expr::ObjectConst(fx.object)],
            "ObjectConst Core.Object",
        ),
        (vec![Expr::ObjectConst(ObjectRef::Null)], "ObjectConst None"),
        (vec![Expr::Return(b(Expr::Nothing))], "Return (Nothing)"),
        (
            vec![Expr::Switch {
                size: 4,
                expr: b(Expr::IntZero),
            }],
            "Switch 4 (IntZero)",
        ),
        (vec![Expr::Stop], "Stop"),
        (
            vec![Expr::Assert {
                line: 7,
                condition: b(Expr::False),
            }],
            "Assert (False)",
        ),
        (
            vec![Expr::Case {
                offset: 0xFFFF,
                value: None,
            }],
            "Case default",
        ),
        (
            vec![Expr::GotoLabel(b(Expr::NameConst(fx.begin)))],
            "GotoLabel (NameConst 'Begin')",
        ),
        (
            vec![Expr::EatString(b(Expr::StringConst(
                b"a\"b\\c\x01\xE9".to_vec(),
            )))],
            r#"EatString (StringConst "a\"b\\c\x01\xE9")"#,
        ),
        (
            vec![Expr::UnicodeStringConst(vec![0x41, 0x263A])],
            r#"UnicodeStringConst "A\u{263A}""#,
        ),
        (
            vec![Expr::Let {
                variable: b(local()),
                value: b(Expr::IntConst(-3)),
            }],
            "Let (LocalVariable L, IntConst -3)",
        ),
        // A bool variable is the token after `EX_BoolVariable`, which
        // `SerializeExpr` reads as the next operand: here the value, and
        // the value as the next statement.
        (
            vec![
                Expr::LetBool {
                    variable: b(Expr::BoolVariable),
                    value: b(Expr::InstanceVariable(fx.p)),
                },
                Expr::True,
            ],
            "LetBool (BoolVariable (InstanceVariable Pkg.C.P), True)",
        ),
        (
            vec![Expr::LetDelegate {
                variable: b(local()),
                value: b(Expr::DelegateProperty(fx.foo)),
            }],
            "LetDelegate (LocalVariable L, DelegateProperty Foo)",
        ),
        (
            vec![Expr::DynArrayElement {
                index: b(Expr::IntZero),
                array: b(local()),
            }],
            "DynArrayElement (IntZero, LocalVariable L)",
        ),
        (
            vec![Expr::ArrayElement {
                index: b(Expr::IntOne),
                array: b(local()),
            }],
            "ArrayElement (IntOne, LocalVariable L)",
        ),
        (
            vec![Expr::New {
                outer: b(Expr::NoObject),
                name: b(Expr::NoObject),
                flags: b(Expr::NoObject),
                class: b(Expr::NoObject),
            }],
            "New (NoObject, NoObject, NoObject, NoObject)",
        ),
        (
            vec![Expr::ClassContext(context(
                Expr::ObjectConst(fx.object),
                Expr::DefaultVariable(fx.p),
            ))],
            "ClassContext skip 2 size 1 (ObjectConst Core.Object, DefaultVariable Pkg.C.P)",
        ),
        (
            vec![Expr::Context(context(
                Expr::SelfObject,
                Expr::InstanceVariable(fx.p),
            ))],
            "Context skip 2 size 1 (Self, InstanceVariable Pkg.C.P)",
        ),
        (
            vec![Expr::MetaCast {
                class: fx.c,
                expr: b(Expr::SelfObject),
            }],
            "MetaCast Pkg.C (Self)",
        ),
        (
            vec![Expr::DynamicCast {
                class: fx.c,
                expr: b(Expr::SelfObject),
            }],
            "DynamicCast Pkg.C (Self)",
        ),
        (
            vec![Expr::Skip {
                size: 3,
                expr: b(Expr::IntOne),
            }],
            "Skip 3 (IntOne)",
        ),
        (
            vec![Expr::VirtualFunction {
                name: fx.foo,
                call: call(vec![Expr::IntZero]),
            }],
            "VirtualFunction Foo (IntZero)",
        ),
        (
            vec![Expr::GlobalFunction {
                name: fx.foo,
                call: call(vec![]),
            }],
            "GlobalFunction Foo",
        ),
        (
            vec![Expr::FinalFunction {
                function: fx.f_ref,
                call: Call {
                    args: vec![],
                    debug_info: Some(b(debug(100))),
                },
            }],
            "FinalFunction Pkg.C.F (DebugInfo version 100 opcode 3)",
        ),
        // `SerializeExpr` reads a delegate call's arguments as statements
        // of their own.
        (
            vec![
                Expr::DelegateFunction {
                    property: fx.p,
                    name: fx.foo,
                },
                Expr::IntOne,
                Expr::EndFunctionParms,
                debug(100),
            ],
            "DelegateFunction Pkg.C.P Foo (IntOne, DebugInfo version 100 opcode 3)",
        ),
        (vec![Expr::IntConst(5)], "IntConst 5"),
        (vec![Expr::FloatConst(1.5)], "FloatConst 1.5"),
        (
            vec![Expr::FloatConst(f32::NAN)],
            "FloatConst NaN(0x7FC00000)",
        ),
        (vec![Expr::NameConst(fx.foo)], "NameConst 'Foo'"),
        (
            vec![Expr::RotationConst {
                pitch: 1,
                yaw: 2,
                roll: 3,
            }],
            "RotationConst 1, 2, 3",
        ),
        (
            vec![Expr::VectorConst {
                x: 1.0,
                y: 2.0,
                z: 0.5,
            }],
            "VectorConst 1.0, 2.0, 0.5",
        ),
        (vec![Expr::ByteConst(7)], "ByteConst 7"),
        (vec![Expr::IntConstByte(9)], "IntConstByte 9"),
        (vec![Expr::IntZero], "IntZero"),
        (vec![Expr::IntOne], "IntOne"),
        (vec![Expr::True], "True"),
        (vec![Expr::False], "False"),
        (vec![Expr::NoObject], "NoObject"),
        (vec![Expr::SelfObject], "Self"),
        (vec![Expr::Nothing], "Nothing"),
        (vec![Expr::EndFunctionParms], "EndFunctionParms"),
        (
            vec![Expr::StructCmpEq {
                structure: fx.c,
                left: b(Expr::IntZero),
                right: b(Expr::IntOne),
            }],
            "StructCmpEq Pkg.C (IntZero, IntOne)",
        ),
        (
            vec![Expr::StructCmpNe {
                structure: fx.c,
                left: b(Expr::IntZero),
                right: b(Expr::IntOne),
            }],
            "StructCmpNe Pkg.C (IntZero, IntOne)",
        ),
        (
            vec![Expr::StructMember {
                property: fx.p,
                expr: b(local()),
            }],
            "StructMember Pkg.C.P (LocalVariable L)",
        ),
        (
            vec![Expr::DynArrayLength(b(local()))],
            "DynArrayLength (LocalVariable L)",
        ),
        (
            vec![Expr::PrimitiveCast {
                cast: 0x3F,
                expr: b(Expr::IntOne),
            }],
            "PrimitiveCast IntToFloat (IntOne)",
        ),
        (
            vec![Expr::PrimitiveCast {
                cast: 0x59,
                expr: b(Expr::IntOne),
            }],
            "PrimitiveCast RotatorToString (IntOne)",
        ),
        // No conversion of the engine's has these numbers.
        (
            vec![Expr::PrimitiveCast {
                cast: 0x46,
                expr: b(Expr::IntOne),
            }],
            "PrimitiveCast 0x46 (IntOne)",
        ),
        (
            vec![Expr::PrimitiveCast {
                cast: 0x10,
                expr: b(Expr::IntOne),
            }],
            "PrimitiveCast 0x10 (IntOne)",
        ),
        (
            vec![Expr::PrimitiveCast {
                cast: 0x5A,
                expr: b(Expr::IntOne),
            }],
            "PrimitiveCast 0x5A (IntOne)",
        ),
        (
            vec![Expr::DynArrayInsert {
                array: b(local()),
                index: b(Expr::IntZero),
                count: b(Expr::IntOne),
            }],
            "DynArrayInsert (LocalVariable L, IntZero, IntOne)",
        ),
        (
            vec![Expr::DynArrayRemove {
                array: b(local()),
                index: b(Expr::IntZero),
                count: b(Expr::IntOne),
            }],
            "DynArrayRemove (LocalVariable L, IntZero, IntOne)",
        ),
        // Debug information of another version isn't part of a call.
        (vec![debug(99)], "DebugInfo version 99 opcode 3"),
        (
            vec![Expr::Native {
                index: 150,
                call: call(vec![Expr::IntZero, Expr::IntOne]),
            }],
            "Native 150 Core.Object.Less_IntInt [<] (IntZero, IntOne)",
        ),
        (
            vec![Expr::Native {
                index: 231,
                call: call(vec![Expr::StringConst(b"x".to_vec())]),
            }],
            r#"Native 231 Core.Object.Log (StringConst "x")"#,
        ),
        (
            vec![Expr::Native {
                index: 300,
                call: call(vec![]),
            }],
            "Native 300 A.B.F | C.D.F",
        ),
        (
            vec![Expr::Native {
                index: 999,
                call: call(vec![]),
            }],
            "Native 999",
        ),
        (vec![Expr::IteratorPop], "IteratorPop"),
        (vec![Expr::IteratorNext], "IteratorNext"),
        (vec![Expr::EndOfScript], "EndOfScript"),
    ]
}

#[test]
fn writes_each_token() {
    let fx = fixture();
    let cases = every_token(&fx);
    let exprs: Vec<Expr> = cases.iter().flat_map(|(e, _)| e.clone()).collect();
    let expected: Vec<&str> = cases.iter().map(|(_, text)| *text).collect();
    assert_eq!(lines(&fx, exprs, Options::default()), expected);
}

#[test]
fn positions_are_shown_when_asked_for() {
    let fx = fixture();
    let exprs = vec![
        Expr::Assert {
            line: 7,
            condition: b(Expr::False),
        },
        debug(99),
    ];
    assert_eq!(
        lines(&fx, exprs, Options { positions: true }),
        [
            "Assert line 7 (False)",
            "DebugInfo version 99 opcode 3 line 1 pos 2"
        ]
    );
}

#[test]
fn references_without_an_owner_are_paths() {
    let fx = fixture();
    let script = Script {
        size: 0,
        exprs: vec![Expr::LocalVariable(fx.l)],
    };
    let listing = disasm::disassemble(
        &fx.package,
        None,
        &script,
        &HashMap::new(),
        Options::default(),
    )
    .unwrap();
    assert_eq!(listing.lines(), ["LocalVariable Pkg.C.F.L"]);
}

#[test]
fn code_that_ends_early_ends_its_operands() {
    let fx = fixture();
    // A bool variable with no variable after it, and a delegate call with
    // no end to its arguments.
    assert_eq!(
        lines(&fx, vec![Expr::BoolVariable], Options::default()),
        ["BoolVariable"]
    );
    let delegate = Expr::DelegateFunction {
        property: fx.p,
        name: fx.foo,
    };
    assert_eq!(
        lines(&fx, vec![delegate, Expr::IntOne], Options::default()),
        ["DelegateFunction Pkg.C.P Foo (IntOne)"]
    );
}

#[test]
fn nodes_have_offsets_roles_and_targets() {
    let fx = fixture();
    let listing = listing(
        &fx,
        vec![
            Expr::Let {
                variable: b(Expr::LocalVariable(fx.l)),
                value: b(Expr::Native {
                    index: 150,
                    call: call(vec![Expr::IntZero, Expr::IntOne]),
                }),
            },
            Expr::Native {
                index: 300,
                call: call(vec![]),
            },
            Expr::Jump(0),
        ],
        Options::default(),
    );
    let [let_, ambiguous, jump] = listing.statements.as_slice() else {
        panic!("three statements");
    };
    assert_eq!(
        (let_.offset, let_.role.as_deref(), &let_.target),
        (0, None, &None)
    );
    let [variable, value] = let_.children.as_slice() else {
        panic!("two operands");
    };
    assert_eq!(variable.offset, 1);
    assert_eq!(variable.role.as_deref(), Some("variable"));
    assert_eq!(
        variable.target,
        Some(Target::Object("Pkg.C.F.L".to_string()))
    );
    assert_eq!(value.offset, 6);
    assert_eq!(value.role.as_deref(), Some("value"));
    assert_eq!(
        value.target,
        Some(Target::Object("Core.Object.Less_IntInt".to_string()))
    );
    let roles: Vec<_> = value.children.iter().map(|c| c.role.clone()).collect();
    assert_eq!(
        roles,
        [Some("arg 1".to_string()), Some("arg 2".to_string())]
    );
    // A number of more than one function refers to none.
    assert_eq!(ambiguous.target, None);
    assert_eq!(jump.target, Some(Target::Code(0)));
    assert_eq!(jump.label, None);
    assert_eq!(let_.label.as_deref(), Some("L1"));
}

#[test]
fn jump_targets_are_labels() {
    let fx = fixture();
    let label = |name, offset| Label { name, offset };
    // Offsets: JumpIfNot 0, Jump 4, Case 7, Iterator 11, Nothing 19 to
    // 22, LabelTable 23 (its entries aligned to 4 bytes), EndOfScript 56.
    let exprs = vec![
        Expr::JumpIfNot {
            offset: 19,
            condition: b(Expr::True),
        },
        Expr::Jump(19),
        Expr::Case {
            offset: 23,
            value: Some(b(Expr::IntOne)),
        },
        // Not where a statement starts.
        Expr::Iterator {
            expr: b(Expr::LocalVariable(fx.l)),
            offset: 5,
        },
        Expr::Nothing,
        Expr::Nothing,
        Expr::Nothing,
        Expr::Nothing,
        Expr::LabelTable(vec![
            label(fx.begin, 0),
            label(fx.other, 19),
            // A second name for a place, and a place no statement starts.
            label(fx.foo, 19),
            label(fx.bar, 5),
            label(fx.none, 0),
        ]),
        Expr::EndOfScript,
    ];
    let listing = listing(&fx, exprs, Options::default());
    assert_eq!(
        listing.lines(),
        [
            "Begin: JumpIfNot Other (True)",
            "Jump Other",
            "Case L1 (IntOne)",
            "Iterator @0005 (LocalVariable L)",
            "Other: Nothing",
            "Nothing",
            "Nothing",
            "Nothing",
            "L1: LabelTable Begin, Other, Foo@0013, Bar@0005",
            "EndOfScript",
        ]
    );
    assert_eq!(listing.place(19), "Other");
    assert_eq!(listing.place(20), "@0014");
    assert_eq!(listing.place(5), "@0005");
}

#[test]
fn an_empty_label_table() {
    let fx = fixture();
    let exprs = vec![
        Expr::Nothing,
        Expr::Nothing,
        Expr::Nothing,
        Expr::LabelTable(vec![]),
    ];
    assert_eq!(
        lines(&fx, exprs, Options::default()),
        ["Nothing", "Nothing", "Nothing", "LabelTable"]
    );
}

#[test]
fn code_that_cant_be_laid_out_is_an_error() {
    let fx = fixture();
    // A label table must be aligned to 4 bytes in memory.
    let script = Script {
        size: 0,
        exprs: vec![Expr::LabelTable(vec![])],
    };
    let error = disasm::disassemble(&fx.package, None, &script, &natives(), Options::default())
        .unwrap_err();
    assert!(error.to_string().contains("aligned"), "{}", error);
}

#[test]
fn node_text_with_and_without_operands() {
    let fx = fixture();
    let listing = listing(
        &fx,
        vec![Expr::Return(b(Expr::Nothing))],
        Options::default(),
    );
    let node = &listing.statements[0];
    assert_eq!(node.text(), "Return (Nothing)");
    assert_eq!(node.children[0].text(), "Nothing");
    assert_eq!(listing.statements.len(), 1);
}

#[test]
fn nodes_in_parts_for_colouring() {
    let fx = fixture();
    let native = |index: u16, args: Vec<Expr>| Expr::Native {
        index,
        call: Call {
            args,
            debug_info: None,
        },
    };
    let listing = listing(
        &fx,
        vec![
            // 0
            Expr::Let {
                variable: b(Expr::LocalVariable(fx.l)),
                value: b(native(
                    150,
                    vec![
                        Expr::IntConst(5),
                        Expr::PrimitiveCast {
                            cast: 0x3F,
                            expr: b(Expr::IntOne),
                        },
                    ],
                )),
            },
            // 14
            Expr::Jump(0),
            // 17
            native(300, vec![]),
            // 20
            native(231, vec![]),
            // 23
            Expr::DebugInfo {
                version: 1,
                line: 0,
                pos: 0,
                opcode: 0,
            },
            Expr::EndOfScript,
        ],
        Options::default(),
    );
    for node in &listing.statements {
        let joined: String = node.parts().into_iter().map(|(_, text)| text).collect();
        assert_eq!(joined, node.text());
    }
    let parts = |i: usize| -> Vec<(Part, String)> { listing.statements[i].parts() };
    let p = |part: Part, text: &str| (part, text.to_string());
    let space = || p(Part::Punctuation, " ");
    assert_eq!(
        parts(0),
        [
            p(Part::Token(Kind::Variable), "Let"),
            p(Part::Punctuation, " ("),
            p(Part::Token(Kind::Variable), "LocalVariable"),
            space(),
            p(Part::Plain, "L"),
            p(Part::Punctuation, ", "),
            p(Part::Token(Kind::Call), "Native"),
            space(),
            p(Part::Plain, "150"),
            space(),
            p(Part::Function, "Core.Object.Less_IntInt"),
            space(),
            p(Part::Symbol, "[<]"),
            p(Part::Punctuation, " ("),
            p(Part::Token(Kind::Constant), "IntConst 5"),
            p(Part::Punctuation, ", "),
            p(Part::Token(Kind::Other), "PrimitiveCast"),
            space(),
            p(Part::Plain, "IntToFloat"),
            p(Part::Punctuation, " ("),
            p(Part::Token(Kind::Constant), "IntOne"),
            p(Part::Punctuation, ")"),
            p(Part::Punctuation, ")"),
            p(Part::Punctuation, ")"),
        ]
    );
    assert_eq!(
        parts(1),
        [
            p(Part::Token(Kind::Control), "Jump"),
            space(),
            p(Part::Label, "L1"),
        ]
    );
    assert_eq!(
        parts(2)[2..],
        [
            p(Part::Plain, "300"),
            space(),
            p(Part::Function, "A.B.F"),
            p(Part::Punctuation, " | "),
            p(Part::Function, "C.D.F"),
        ]
    );
    assert_eq!(parts(3)[4], p(Part::Function, "Core.Object.Log"));
    assert_eq!(
        parts(4)[2],
        p(Part::Token(Kind::Filler), "version 1 opcode 0")
    );
    assert_eq!(parts(5), [p(Part::Token(Kind::Filler), "EndOfScript")]);
}

const FUNC_NATIVE: u32 = 0x400;
const FUNC_OPERATOR: u32 = 0x1000;

/// `A.u`: class `Base`, with the operator `<` (native 150), `Log` (native
/// 231), a function with no number, and an import of `B` (each package
/// imports the other). `B.u`: class `Other`, with `Log2` (native 231 too),
/// importing `A`, the missing package `Missing` and a class of `A`'s.
fn native_packages(dir: &std::path::Path) {
    let mut a = Builder::new();
    a.package("B");
    let base = a.export(0, 0, "Base");
    let plain = a.function(base, "Plain", "Plain", 0, 0, 0, 0, 0);
    let log = a.function(base, "Log", "Log", 0, plain, FUNC_NATIVE, 231, 0);
    let less = a.function(
        base,
        "Less_IntInt",
        "<",
        0,
        log,
        FUNC_NATIVE | FUNC_OPERATOR,
        150,
        24,
    );
    a.set_class(base, 0, less, vec![]);
    // A class that can't be read.
    let broken = a.export(0, 0, "Broken");
    a.set_data(broken, vec![0xFF]);
    a.write(dir, "A.u");

    let mut b = Builder::new();
    let package_a = b.package("A");
    b.import("Core", "Class", package_a, "Base");
    b.package("Missing");
    let other = b.export(0, 0, "Other");
    let log2 = b.function(other, "Log2", "Log2", 0, 0, FUNC_NATIVE, 231, 0);
    b.set_class(other, 0, log2, vec![]);
    b.write(dir, "B.u");
}

fn packages(dir: &std::path::Path) -> Packages {
    Packages::new(vec![SearchPath::from_pattern(dir, "*.u")])
}

#[test]
fn natives_are_found_in_the_package_and_those_it_imports() {
    let dir = TempDir::new().unwrap();
    native_packages(dir.path());
    let packages = packages(dir.path());
    let b = packages.get("B").unwrap();
    let natives = packages.natives(&b);
    let paths = |index: u16| -> Vec<(String, Option<String>)> {
        natives
            .natives(index)
            .into_iter()
            .map(|f| (f.path, f.symbol))
            .collect()
    };
    assert_eq!(
        paths(150),
        [("A.Base.Less_IntInt".to_string(), Some("<".to_string()))]
    );
    assert_eq!(
        paths(231),
        [
            ("A.Base.Log".to_string(), None),
            ("B.Other.Log2".to_string(), None)
        ]
    );
    assert_eq!(natives.len(), 2);
    // Kept: asked again, the same.
    assert_eq!(packages.natives(&b), natives);
}

#[test]
fn natives_are_worked_out_again_when_a_package_is_replaced() {
    let dir = TempDir::new().unwrap();
    native_packages(dir.path());
    let packages = packages(dir.path());
    let a = packages.get("A").unwrap();
    assert_eq!(packages.natives(&a).len(), 2);
    // `A` again, without `Base`.
    let mut other = Builder::new();
    other.export(0, 0, "Empty");
    let mut empty = Package::from_bytes(&other.bytes()).unwrap();
    empty.name = "A".to_string();
    let empty = packages.add(empty);
    let natives = packages.natives(&empty);
    assert!(natives.is_empty(), "{:?}", natives);
}
