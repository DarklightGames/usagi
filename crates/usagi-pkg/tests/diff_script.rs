//! Comparing classes and the objects of their scripts by what they
//! declare and by their code.

mod common;

use common::builder::*;
use common::index;
use common::{PackageBytes, SummaryBytes};
use usagi_pkg::archive::{FString, NameRef};
use usagi_pkg::diff::{CodeLine, ExportDiff, Options, PackageDiff, Side, diff_with};
use usagi_pkg::script::{Expr, Label};
use usagi_pkg::{
    Class, Const, Dependency, Enum, Field, Function, Guid, Package, Packages, PropertyDecl,
    PropertyKind, State, TextBuffer,
};

fn made(build: impl FnOnce(&mut Builder)) -> Package {
    let mut b = Builder::new();
    build(&mut b);
    let mut package = Package::from_bytes(&b.bytes()).unwrap();
    package.name = "MyPkg".to_string();
    package
}

fn compare(old: Package, new: Package, positions: bool) -> PackageDiff {
    compare_with(
        old,
        new,
        Options {
            positions,
            ..Options::default()
        },
    )
}

fn compare_with(old: Package, new: Package, options: Options) -> PackageDiff {
    let (old_packages, new_packages) = (Packages::new(Vec::new()), Packages::new(Vec::new()));
    let old = old_packages.add(old);
    let new = new_packages.add(new);
    diff_with(
        &Side {
            packages: &old_packages,
            package: &old,
            exports: None,
        },
        &Side {
            packages: &new_packages,
            package: &new,
            exports: None,
        },
        options,
    )
}

fn export<'a>(diff: &'a PackageDiff, reference: &str) -> &'a ExportDiff {
    let references: Vec<&str> = diff.exports.iter().map(|e| e.reference.as_str()).collect();
    diff.exports
        .iter()
        .find(|e| e.reference == reference)
        .unwrap_or_else(|| panic!("{} isn't in {:?}", reference, references))
}

/// The names of the fields that differ, with their values.
fn declared(export: &ExportDiff) -> Vec<(&str, Option<&str>, Option<&str>)> {
    export
        .declaration
        .iter()
        .map(|p| (p.name.as_str(), p.old.as_deref(), p.new.as_deref()))
        .collect()
}

fn texts(lines: &[CodeLine]) -> Vec<&str> {
    lines.iter().map(|l| l.text.as_str()).collect()
}

/// A function `F` returning `value`, with `flags`, at `line`.
fn function_package(flags: u32, value: i32, line: i32) -> Package {
    made(|b| {
        let f = b.function_with_code(0, "F", vec![]);
        let mut structure = b.structure("F", 0, 0);
        structure.line = line;
        structure.script.exprs = vec![
            Expr::Return(Box::new(Expr::IntConst(value))),
            Expr::Native {
                index: 150,
                call: Default::default(),
            },
        ];
        b.set_function(
            f,
            Function {
                structure,
                flags,
                ..Function::default()
            },
        );
    })
}

#[test]
fn functions_are_compared_by_their_code_and_declaration() {
    let diff = compare(
        function_package(0, 1, 10),
        function_package(1, 2, 20),
        false,
    );
    let f = export(&diff, "Function'MyPkg.F'");
    assert_eq!(
        declared(f),
        [("FunctionFlags", Some("0x00000000"), Some("0x00000001"))]
    );
    let code = f.code.as_ref().unwrap();
    assert_eq!(texts(&code.old), ["Return (IntConst 1)", "Native 150"]);
    assert_eq!(texts(&code.new), ["Return (IntConst 2)", "Native 150"]);
    // What's compared: the text, in any case.
    assert_eq!(code.new[0].key, code.new[0].text.to_lowercase());
    assert!(f.has_changes(false));
}

#[test]
fn what_an_object_declares() {
    use std::collections::HashMap;
    use usagi_pkg::diff::declaration;
    use usagi_pkg::disasm;
    let package = function_package(1, 1, 10);
    let natives = HashMap::new();
    let f = 0;
    let fields = declaration(&package, f, &natives, disasm::Options { positions: true }).unwrap();
    assert_eq!(
        fields[0],
        ("FunctionFlags".to_string(), "0x00000001".to_string())
    );
    assert!(fields.contains(&("Line".to_string(), "10".to_string())));
    let fields = declaration(&package, f, &natives, disasm::Options::default()).unwrap();
    assert!(!fields.iter().any(|(name, _)| name == "Line"));
    // What can't be read.
    let broken = made(|b| {
        let f = b.function_with_code(0, "F", vec![]);
        b.set_data(f, vec![0, 0]);
    });
    assert!(declaration(&broken, 0, &natives, disasm::Options::default()).is_err());
}

#[test]
fn positions_are_compared_only_when_asked_for() {
    let old = || function_package(0, 1, 10);
    let new = || function_package(0, 1, 20);
    assert!(compare(old(), new(), false).exports.is_empty());
    let diff = compare(old(), new(), true);
    assert_eq!(
        declared(export(&diff, "Function'MyPkg.F'")),
        [("Line", Some("10"), Some("20"))]
    );
}

#[test]
fn code_the_same_but_for_notes_is_the_same() {
    // Natives' names depend on the packages found, not the code.
    let mut b = Builder::new();
    let base = b.export(0, 0, "Base");
    let less = b.function(base, "Less_IntInt", "<", 0, 0, 0x400, 150, 24);
    b.set_class(base, 0, less, vec![]);
    let f = b.function_with_code(0, "F", vec![]);
    let mut structure = b.structure("F", 0, 0);
    structure.script.exprs = vec![Expr::Native {
        index: 150,
        call: Default::default(),
    }];
    b.set_function(
        f,
        Function {
            structure,
            ..Function::default()
        },
    );
    let mut with_base = Package::from_bytes(&b.bytes()).unwrap();
    with_base.name = "MyPkg".to_string();
    // The same, without `Base`'s function's number.
    b.set_function(less, Function::default());
    let mut without = Package::from_bytes(&b.bytes()).unwrap();
    without.name = "MyPkg".to_string();
    let diff = compare(with_base, without, false);
    assert!(
        diff.exports.iter().all(|e| e.code.is_none()),
        "{:?}",
        diff.exports
    );
}

/// A package with one of each script object, and a class. `new` changes
/// something about each.
fn every_kind(new: bool) -> Package {
    made(|b| {
        let v = i32::from(new);
        let class = b.export(0, 0, "C");
        let core = b.package("Core");
        let object = b.import("Core", "Class", core, "Object");
        let label = NameRef(b.name("Begin"));
        let none = NameRef(0);

        // A property of each kind, the same in both, and one that differs.
        let kinds = [
            PropertyKind::Byte {
                enumeration: ob(object),
            },
            PropertyKind::Int,
            PropertyKind::Bool,
            PropertyKind::Float,
            PropertyKind::Object { class: ob(object) },
            PropertyKind::Class {
                class: ob(object),
                meta_class: ob(object),
            },
            PropertyKind::Name,
            PropertyKind::Str,
            PropertyKind::Delegate {
                function: ob(object),
            },
            PropertyKind::FixedArray {
                inner: ob(object),
                count: 2,
            },
            PropertyKind::Array { inner: ob(object) },
            PropertyKind::Map {
                key: ob(object),
                value: ob(object),
            },
            PropertyKind::Struct {
                structure: ob(object),
            },
            PropertyKind::Pointer,
        ];
        let mut next = 0;
        for (i, kind) in kinds.into_iter().enumerate() {
            next = b.property(class, &format!("P{}", i), kind, 1, 0, next);
        }
        let category = NameRef(b.name(if new { "Display" } else { "Hidden" }));
        let changed = b.property_decl(
            class,
            "Changed",
            PropertyDecl {
                field: Field {
                    super_field: ob(0),
                    next: ob(next),
                },
                array_dim: 1 + v,
                // CPF_Net and CPF_CommentString in the new one.
                flags: if new { 0x0200_0020 } else { 0 },
                category,
                rep_offset: new.then_some(4),
                comment: new.then(|| FString::Latin1(b"A comment".to_vec())),
                kind: PropertyKind::Int,
            },
        );

        // A struct, an enum, a constant and a text buffer.
        let structure = b.core_class("Struct");
        let s = b.export(structure, class, "S");
        let mut s_data = b.structure("S", 0, 0);
        s_data.struct_flags = Some(v as u32);
        s_data.field.next = ob(changed);
        let s_data = [vec![0], b.saved(s_data)].concat();
        b.set_data(s, s_data);
        let enumeration = b.core_class("Enum");
        let e = b.export(enumeration, class, "E");
        let names = vec![
            NameRef(b.name("A")),
            NameRef(b.name(if new { "C" } else { "B" })),
        ];
        let e_data = [
            vec![0],
            b.saved(Enum {
                field: Field {
                    super_field: ob(0),
                    next: ob(s),
                },
                names,
            }),
        ]
        .concat();
        b.set_data(e, e_data);
        let constant = b.core_class("Const");
        let k = b.export(constant, class, "K");
        let k_data = [
            vec![0],
            b.saved(Const {
                field: Field {
                    super_field: ob(0),
                    next: ob(e),
                },
                value: FString::Latin1(format!("{}", v).into_bytes()),
            }),
        ]
        .concat();
        b.set_data(k, k_data);
        let text = b.core_class("TextBuffer");
        let t = b.export(text, class, "ScriptText");
        let t_data = [
            vec![0],
            b.saved(TextBuffer {
                pos: v,
                top: v,
                text: FString::Latin1(format!("class C;\n// {}\n", v).into_bytes()),
            }),
        ]
        .concat();
        b.set_data(t, t_data);

        // A state with a label, and a function with what old packages
        // store.
        let state = b.state_with_code(class, "Idle", vec![]);
        let mut st = b.structure("Idle", 0, 0);
        st.field.next = ob(k);
        st.script.exprs = vec![
            Expr::Stop,
            Expr::Nothing,
            Expr::Nothing,
            Expr::LabelTable(vec![
                Label {
                    name: label,
                    offset: 0,
                },
                Label {
                    name: none,
                    offset: 0,
                },
            ]),
        ];
        let st_data = [
            vec![0],
            b.saved(State {
                structure: st,
                probe_mask: v as u64,
                ignore_mask: v as u64,
                label_table_offset: if new { 3 } else { 0xFFFF },
                state_flags: v as u32,
            }),
        ]
        .concat();
        b.set_data(state, st_data);
        let f = b.function_with_code(class, "F", vec![]);
        let mut fs = b.structure("F", 0, 0);
        fs.field.next = ob(state);
        b.set_function(
            f,
            Function {
                structure: fs,
                native: v as u16,
                operator_precedence: v as u8,
                // FUNC_Net in the new one.
                flags: if new { 0x40 } else { 0 },
                rep_offset: new.then_some(8),
                ..Function::default()
            },
        );

        // The class.
        let config = NameRef(b.name(if new { "Game" } else { "System" }));
        let mut cs = b.structure("C", 0, f);
        cs.script_text = ob(t);
        cs.script.exprs = vec![Expr::IntConst(v)];
        let mut data = b.saved(Class {
            state: State {
                structure: cs,
                ..State::default()
            },
            flags: v as u32,
            guid: Guid {
                a: v as u32,
                b: 0,
                c: 0,
                d: 0,
            },
            dependencies: vec![Dependency {
                class: ob(object),
                deep: v as u32,
                script_text_crc: v as u32,
            }],
            package_imports: vec![config],
            within: Some(ob(if new { object } else { 0 })),
            config_name: Some(config),
            hide_categories: Some(vec![config]),
            ..Class::default()
        });
        data.push(0);
        b.set_data(class, data);
    })
}

#[test]
fn every_kind_of_script_object_is_compared() {
    let diff = compare(every_kind(false), every_kind(true), true);
    let field_names = |reference: &str| -> Vec<&str> {
        declared(export(&diff, reference))
            .into_iter()
            .map(|(name, _, _)| name)
            .collect()
    };
    assert_eq!(
        declared(export(&diff, "IntProperty'MyPkg.C.Changed'")),
        [
            ("ArrayDim", Some("1"), Some("2")),
            ("PropertyFlags", Some("0x00000000"), Some("0x02000020")),
            ("Category", Some("Hidden"), Some("Display")),
            ("RepOffset", None, Some("4")),
            ("Comment", None, Some("A comment")),
        ]
    );
    assert_eq!(field_names("Struct'MyPkg.C.S'"), ["StructFlags"]);
    assert_eq!(
        declared(export(&diff, "Enum'MyPkg.C.E'")),
        [("Names", Some("A, B"), Some("A, C"))]
    );
    assert_eq!(
        declared(export(&diff, "Const'MyPkg.C.K'")),
        [("Value", Some("0"), Some("1"))]
    );
    assert_eq!(
        field_names("TextBuffer'MyPkg.C.ScriptText'"),
        ["Text", "Pos", "Top"]
    );
    assert_eq!(
        declared(export(&diff, "State'MyPkg.C.Idle'")),
        [
            (
                "ProbeMask",
                Some("0x0000000000000000"),
                Some("0x0000000000000001")
            ),
            (
                "IgnoreMask",
                Some("0x0000000000000000"),
                Some("0x0000000000000001")
            ),
            ("LabelTable", Some("None"), Some("LabelTable")),
            ("StateFlags", Some("0x00000000"), Some("0x00000001")),
        ]
    );
    assert_eq!(
        field_names("Function'MyPkg.C.F'"),
        ["FunctionFlags", "Native", "OperatorPrecedence", "RepOffset"]
    );
    let class = export(&diff, "Class'MyPkg.C'");
    assert_eq!(
        declared(class),
        [
            ("ClassFlags", Some("0x00000000"), Some("0x00000001")),
            (
                "ClassGuid",
                Some("00000000000000000000000000000000"),
                Some("00000001000000000000000000000000")
            ),
            (
                "Dependencies",
                Some("Core.Object"),
                Some("Core.Object (deep)")
            ),
            (
                "DependencyCRCs",
                Some("Core.Object=0x00000000"),
                Some("Core.Object=0x00000001")
            ),
            ("PackageImports", Some("System"), Some("Game")),
            ("Within", Some("None"), Some("Core.Object")),
            ("ConfigName", Some("System"), Some("Game")),
            ("HideCategories", Some("System"), Some("Game")),
        ]
    );
    let code = class.code.as_ref().unwrap();
    assert_eq!(
        (texts(&code.old), texts(&code.new)),
        (vec!["IntConst 0"], vec!["IntConst 1"])
    );
    // The properties of each kind are the same, but for where they are.
    assert!(
        diff.exports
            .iter()
            .all(|e| !e.reference.contains(".P") || !e.has_changes(false)),
        "{:?}",
        diff.exports
    );
}

/// A package of version 61, whose names are null-terminated strings.
fn old_package(build: impl FnOnce(&mut Builder)) -> Package {
    let mut b = Builder::new();
    b.version = 61;
    build(&mut b);
    let bytes = PackageBytes {
        summary: SummaryBytes {
            file_version: b.version | b.licensee << 16,
            ..SummaryBytes::default()
        },
        names: b
            .names
            .iter()
            .map(|text| [text.as_bytes(), &[0], &0x0007_0010u32.to_le_bytes()].concat())
            .collect(),
        imports: b.imports.clone(),
        exports: b.exports.clone(),
        data: b.data.clone(),
    }
    .bytes();
    let mut package = Package::from_bytes(&bytes).unwrap();
    package.name = "MyPkg".to_string();
    package
}

#[test]
fn what_old_packages_store_is_compared() {
    let build = |size: i32| {
        old_package(move |b| {
            // Without struct flags (before licensee version 26).
            b.licensee = 0;
            let text = b.core_class("TextBuffer");
            let t = b.export(text, 0, "ScriptText");
            let t_data = [
                vec![0],
                b.saved(TextBuffer {
                    pos: size,
                    top: 0,
                    text: FString::Latin1(format!("// {}", size).into_bytes()),
                }),
            ]
            .concat();
            b.set_data(t, t_data);
            let f = b.function_with_code(0, "F", vec![]);
            let structure = b.structure("F", 0, 0);
            b.set_function(
                f,
                Function {
                    structure,
                    parms_size: Some(size as u16),
                    num_parms: Some(size as u8),
                    return_value_offset: Some(size as u16),
                    ..Function::default()
                },
            );
            let structure = b.structure("C", 0, 0);
            let mut data = b.saved(Class {
                state: State {
                    structure,
                    ..State::default()
                },
                old_class_record_size: Some(size),
                ..Class::default()
            });
            data.push(0);
            let class = b.export(0, 0, "C");
            b.set_data(class, data);
        })
    };
    let diff = compare(build(1), build(2), false);
    let names = |reference: &str| -> Vec<&str> {
        declared(export(&diff, reference))
            .into_iter()
            .map(|(name, _, _)| name)
            .collect()
    };
    assert_eq!(
        names("Function'MyPkg.F'"),
        ["ParmsSize", "ReturnValueOffset", "NumParms"]
    );
    assert_eq!(names("Class'MyPkg.C'"), ["OldClassRecordSize"]);
    // Its cursor is a position.
    assert_eq!(names("TextBuffer'MyPkg.ScriptText'"), ["Text"]);
}

#[test]
fn script_objects_that_cant_be_read() {
    let build = |cut_old: bool| {
        made(move |b| {
            let f = b.function_with_code(0, "F", vec![]);
            let g = b.function_with_code(0, "G", vec![]);
            // A function cut short: `F` in the old package, `G` in the new.
            let cut = if cut_old { f } else { g };
            b.set_data(cut, vec![0, 0]);
        })
    };
    let diff = compare(build(true), build(false), false);
    let f = export(&diff, "Function'MyPkg.F'");
    assert!(f.old_error.is_some() && f.new_error.is_none());
    let g = export(&diff, "Function'MyPkg.G'");
    assert!(g.old_error.is_none() && g.new_error.is_some());
    assert!(f.declaration.is_empty() && f.code.is_none());
}

#[test]
fn script_objects_of_each_kind_that_cant_be_read() {
    let kinds = [
        "State",
        "Struct",
        "Enum",
        "Const",
        "TextBuffer",
        "IntProperty",
    ];
    let build = || {
        made(|b| {
            for kind in kinds {
                let class = b.core_class(kind);
                let export = b.export(class, 0, kind);
                // No tagged properties, then nothing.
                b.set_data(export, vec![0]);
            }
            // Tagged properties that can't be read.
            let function = b.core_class("Function");
            let tagged = b.export(function, 0, "Tagged");
            b.set_data(tagged, vec![0x7F]);
            // A struct whose field can't be read.
            let structure = b.core_class("Struct");
            let s = b.export(structure, 0, "WithField");
            let int_property = b.core_class("IntProperty");
            let field = b.export(int_property, s, "Field");
            b.set_data(field, vec![0x7F]);
            let data = b.structure("WithField", 0, field);
            let data = [vec![0], b.saved(data)].concat();
            b.set_data(s, data);
        })
    };
    let diff = compare(build(), build(), false);
    let references = kinds
        .iter()
        .map(|kind| format!("{}'MyPkg.{}'", kind, kind))
        .chain([
            "Function'MyPkg.Tagged'".to_string(),
            "Struct'MyPkg.WithField'".to_string(),
        ]);
    for reference in references {
        let e = export(&diff, &reference);
        assert!(
            e.old_error.is_some() && e.new_error.is_some(),
            "{} reads",
            reference
        );
    }
}

/// Class `C`, with a name `Tag`, a string `Title` and an int `Doc` with
/// `comment`; a function `F`, with a local spelled `name`, whose code is
/// `name = string; return 'name';`; and an object `Obj` of `C`, with `Tag`
/// `name` and `Title` `string`.
fn cased(name: &str, string: &[u8], comment: &str) -> Package {
    made(|b| {
        let class = b.export(0, 0, "C");
        let tag = b.property(class, "Tag", PropertyKind::Name, 1, 0, 0);
        let title = b.property(class, "Title", PropertyKind::Str, 1, 0, tag);
        let doc = b.property_decl(
            class,
            "Doc",
            PropertyDecl {
                field: Field {
                    super_field: ob(0),
                    next: ob(title),
                },
                array_dim: 1,
                // CPF_CommentString.
                flags: 0x0200_0000,
                category: NameRef(0),
                rep_offset: None,
                comment: Some(FString::Latin1(comment.as_bytes().to_vec())),
                kind: PropertyKind::Int,
            },
        );
        let f = b.function_with_code(class, "F", vec![]);
        let l = b.property(f, name, PropertyKind::Int, 1, 0, 0);
        let mut structure = b.structure("F", 0, l);
        structure.script.exprs = vec![
            Expr::Let {
                variable: Box::new(Expr::LocalVariable(ob(l))),
                value: Box::new(Expr::StringConst(string.to_vec())),
            },
            Expr::Return(Box::new(Expr::NameConst(NameRef(b.name(name))))),
            Expr::EndOfScript,
        ];
        b.set_function(
            f,
            Function {
                structure,
                ..Function::default()
            },
        );
        b.set_class(class, 0, doc, vec![]);
        let object = b.export(class, 0, "Obj");
        let name_index = b.name(name);
        let mut tags = b.simple("Tag", NAME, &index(name_index));
        let text = [index(string.len() as i32 + 1), string.to_vec(), vec![0]].concat();
        tags.extend(b.simple("Title", STR, &text));
        tags.push(0);
        b.set_data(object, tags);
    })
}

/// The references of the exports that differ, and what of them.
fn differences(diff: &PackageDiff) -> Vec<(String, Vec<String>)> {
    diff.exports
        .iter()
        .filter(|e| e.has_changes(false))
        .map(|e| {
            let mut what: Vec<String> = e
                .properties
                .iter()
                .chain(&e.declaration)
                .map(|p| p.name.clone())
                .collect();
            if e.code.is_some() {
                what.push("code".to_string());
            }
            (e.reference.clone(), what)
        })
        .collect()
}

#[test]
fn names_are_compared_in_any_case() {
    let base = || cased("Damage", b"Hi", "A comment");
    let match_case = Options {
        match_case: true,
        ..Options::default()
    };
    let owned = |list: &[(&str, &[&str])]| -> Vec<(String, Vec<String>)> {
        list.iter()
            .map(|(r, w)| (r.to_string(), w.iter().map(|s| s.to_string()).collect()))
            .collect()
    };
    // Names, in properties, declarations and code: the same in any case.
    let renamed = || cased("DAMAGE", b"Hi", "A comment");
    assert_eq!(differences(&compare(base(), renamed(), false)), []);
    // Unless asked to match their case.
    assert_eq!(
        differences(&compare_with(base(), renamed(), match_case)),
        owned(&[
            // The local itself is matched by its path, in any case.
            ("Function'MyPkg.C.F'", &["Children", "code"]),
            ("C'MyPkg.Obj'", &["Tag"]),
        ])
    );
    // Strings keep their case: a string's, and a comment's.
    assert_eq!(
        differences(&compare(base(), cased("Damage", b"hi", "A comment"), false)),
        owned(&[
            ("Function'MyPkg.C.F'", &["code"]),
            ("C'MyPkg.Obj'", &["Title"]),
        ])
    );
    assert_eq!(
        differences(&compare(base(), cased("Damage", b"Hi", "a comment"), false)),
        owned(&[("IntProperty'MyPkg.C.Doc'", &["Comment"])])
    );
    // A string with a quote in it, escaped in code and not in T3D: what
    // follows the quote is still the string's.
    let quoted = |text: &[u8]| cased("Damage", text, "A comment");
    assert_eq!(
        differences(&compare(quoted(b"a\"B"), quoted(b"a\"b"), false)),
        owned(&[
            ("Function'MyPkg.C.F'", &["code"]),
            ("C'MyPkg.Obj'", &["Title"]),
        ])
    );
    assert_eq!(
        differences(&compare(quoted(b"a\"B"), quoted(b"A\"B"), false)),
        owned(&[
            ("Function'MyPkg.C.F'", &["code"]),
            ("C'MyPkg.Obj'", &["Title"]),
        ])
    );
}
