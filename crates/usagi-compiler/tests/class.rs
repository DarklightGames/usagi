//! A class's text and record from source, without any package.

use usagi_compiler::{
    CompileError, ParentClass, class_header, class_text, probe_bit, probe_mask, state_header,
};
use usagi_core::ast::{ClassDeclaration, ProgramStatement};

fn header(
    source: &str,
    parent: Option<&ParentClass>,
) -> Result<usagi_compiler::ClassHeader, CompileError> {
    let program = usagi_core::parse_program(source)
        .expect("it parses")
        .program;
    for statement in &program.statements {
        if let ProgramStatement::ClassDeclaration(c) = &statement.data {
            let class: &ClassDeclaration = &c.data;
            return class_header(class, parent, |_| Some(7), |_| false);
        }
    }
    panic!("no class");
}

fn parent() -> ParentClass {
    ParentClass {
        flags: 0x1000 | 0x200 | 0x10,
        config_name: "Game".into(),
        hide_categories: vec!["Movement".into(), "Lighting".into()],
        native: false,
    }
}

#[test]
fn a_class_takes_what_its_parent_passes_on() {
    let h = header("class A extends B;", Some(&parent())).unwrap();
    // Edit-inline-new and placeable are inherited, parsed is not.
    assert_eq!(h.flags, 0x1000 | 0x200 | 0x10 | 0x2);
    assert_eq!(h.config_name, "Game");
    assert_eq!(h.hide_categories, ["Movement", "Lighting"]);
    let h = header("class Object;", None).unwrap();
    assert_eq!(h.config_name, "System");
}

#[test]
fn modifiers_change_the_flags_in_order() {
    let h = header(
        "class A extends B abstract notplaceable noteditinlinenew hidecategories(Force) showcategories(movement) config(User) guid(1, 2, 3, FOO) transient safereplace perobjectconfig hidedropdown collapsecategories dontcollapsecategories parseconfig cacheexempt exportstructs nativereplication instanced editinlinenew placeable;",
        Some(&parent()),
    )
    .unwrap();
    assert_eq!(h.config_name, "User");
    assert_eq!(h.hide_categories, ["Lighting", "Force"]);
    assert_eq!(h.guid, [1, 2, 3, 7]);
    let flags = h.flags;
    for (flag, on) in [
        (0x1, true),        // abstract
        (0x8, true),        // transient
        (0x40, true),       // safe replace
        (0x200, true),      // placeable, again
        (0x400, true),      // per object config
        (0x800, true),      // native replication
        (0x1000, true),     // edit inline new, again
        (0x2000, false),    // collapse categories, undone
        (0x4000, true),     // export structs
        (0x20_0000, true),  // instanced
        (0x40_0000, true),  // hide drop down
        (0x80_0000, true),  // cache exempt
        (0x100_0000, true), // parse config
    ] {
        assert_eq!(flags & flag != 0, on, "{flag:#x}");
    }
    let h = header(
        "class A extends B notplaceable noteditinlinenew;",
        Some(&parent()),
    )
    .unwrap();
    assert_eq!(h.flags & (0x200 | 0x1000), 0);
}

#[test]
fn native_classes_and_their_limits() {
    let native = ParentClass {
        native: true,
        ..parent()
    };
    let h = header("class A extends B native noexport;", Some(&native)).unwrap();
    assert!(h.native);
    assert!(h.flags & 0x100 != 0);
    let h = header("class A extends B intrinsic;", Some(&native)).unwrap();
    assert!(h.native);
    let e = header("class A extends B native;", Some(&parent())).unwrap_err();
    assert!(
        e.message
            .contains("Native classes cannot expand non-native classes")
    );
    let e = header("class A extends B noexport;", Some(&parent())).unwrap_err();
    assert!(e.message.contains("noexport"));
}

#[test]
fn what_the_variables_hold_sets_config_localized_and_cacheable() {
    let program = usagi_core::parse_program("class A extends B;")
        .unwrap()
        .program;
    let ProgramStatement::ClassDeclaration(c) = &program.statements[0].data else {
        panic!()
    };
    let h = class_header(
        &c.data,
        None,
        |_| None,
        |flag| flag == 0x4000 || flag == 0x8000,
    )
    .unwrap();
    assert!(h.flags & 0x4 != 0 && h.flags & 0x20 != 0 && h.flags & 0x200_0000 == 0);
    let h = class_header(&c.data, None, |_| None, |flag| flag == 0x100_0000).unwrap();
    assert!(h.flags & 0x200_0000 != 0);
}

#[test]
fn bad_modifiers_are_errors() {
    for (source, message) in [
        ("class A extends B hidecategories;", "Missing '('"),
        (
            "class A extends B showcategories(1);",
            "Expected category name",
        ),
        ("class A extends B config(1);", "Missing configuration name"),
        ("class A extends B config();", "Missing configuration name"),
        ("class A extends B guid;", "Missing '('"),
        ("class A extends B guid(1);", "Missing ','"),
        (
            "class A extends B guid(1, 2, 3, 4.5);",
            "Missing constant integer",
        ),
        (
            "class A extends B guid(1, 2, 3, \"x\");",
            "Missing constant integer",
        ),
    ] {
        match header(source, Some(&parent())) {
            Err(e) => assert!(e.message.contains(message), "{source}: {e}"),
            Ok(_) => panic!("{source} compiled"),
        }
    }
}

#[test]
fn the_text_is_what_ucc_imports() {
    let text = class_text(
        "class A extends B;\r\n\
         // a comment\n\
         var int X; /* one */ var int Y;\n\
         /* two\n\
         defaultproperties\n\
         */\n\
         cpptext\n\
         {\n\
         \tvoid Foo();\n\
         }\n\
         defaultproperties\n\
         {\n\
         \tX=1 // one\n\
         \t/* x */\n\
         \tY=\"a//b\"\n\
         \t// gone\n\
         }\n\
         var int Z;\n",
    );
    assert_eq!(
        text.script_text,
        "class A extends B;\r\n// a comment\r\nvar int X; /* one */ var int Y;\r\n/* two\r\n\
         defaultproperties\r\n*/\r\n// (cpptext)\r\n// (cpptext)\r\n// (cpptext)\r\n// (cpptext)\r\n\
         var int Z;\r\n"
    );
    assert_eq!(text.cpp_text, "\tvoid Foo();\r\n");
    assert_eq!(
        text.default_properties,
        "{\r\n\tX=1 \r\n\t\r\n\tY=\"a//b\"\r\n\t\r\n"
    );
}

#[test]
fn long_lines_are_read_in_pieces() {
    let long = "x".repeat(5000);
    let text = class_text(&format!("{long}\nvar int A;\n"));
    assert_eq!(
        text.script_text.len(),
        5000 + 2 + 2 + "var int A;".len() + 2 - 0
    );
    assert!(text.script_text.contains("\r\n"));
    // Quoted `//`, escaped quotes and an unterminated string.
    let text =
        class_text("var string S; // \"x\nvar string T \"a\\\"//b\"; // c\nvar string U \"open\n");
    assert_eq!(text.script_text.matches("\r\n").count(), 3);
    assert_eq!(class_text("").script_text, "");
}

#[test]
fn probe_masks_follow_defined_probes() {
    assert_eq!(probe_bit("tick"), Some(1 << 36));
    assert_eq!(probe_bit("Destroyed"), Some(1 << 1));
    assert_eq!(probe_bit("All"), Some(1 << 63));
    assert_eq!(probe_bit("PostRender"), None);
    let program = usagi_core::parse_program(
        "class A extends B;\nfunction Tick(float D) { }\nfunction Touch(Actor Other);\nfunction Foo() { }\n\
         auto simulated state() S extends T { ignores Timer, Bump, Whatever; function Trigger(Actor A, Pawn P) { } }",
    )
    .unwrap()
    .program;
    let functions = program.statements.iter().filter_map(|s| match &s.data {
        ProgramStatement::FunctionDeclaration(f) => Some(&f.data),
        _ => None,
    });
    assert_eq!(probe_mask(functions, 1), 1 | (1 << 36));
    let state = program
        .statements
        .iter()
        .find_map(|s| match &s.data {
            ProgramStatement::StateDeclaration(state) => Some(state),
            _ => None,
        })
        .unwrap();
    let h = state_header(state, 1 << 5);
    assert_eq!(h.flags, 1 | 2 | 4);
    assert_eq!(h.probe_mask, (1 << 5) | (1 << 6));
    assert_eq!(h.ignore_mask, !((1u64 << 8) | (1 << 15)));
}

#[test]
fn replication_block_position() {
    use usagi_compiler::replication_position;
    // The line and offset just past the block's brace.
    let text = "class A;\r\nvar int X;\r\nreplication\r\n{\r\n    reliable if (true) X;\r\n}\r\n";
    let brace = text.find('{').unwrap() as i32 + 1;
    assert_eq!(replication_position(text), Some((4, brace)));
    // On the same line, in any case.
    assert_eq!(
        replication_position("class A;\nREPLICATION {\n}\n"),
        Some((2, 22))
    );
    // Not in comments, strings or function bodies.
    let hidden = "// replication {\n/* replication\n{ */ var string S = \"replication {\";\nfunction F() { replication {} }\n";
    assert_eq!(replication_position(hidden), None);
    assert_eq!(replication_position("class A;"), None);
    // Characters outside the basic plane count as two units.
    assert_eq!(
        replication_position("//\u{1F430}\nreplication{"),
        Some((2, 5 + 12))
    );
}

#[test]
fn replicated_functions_flags() {
    use usagi_compiler::net_flags;
    assert_eq!(net_flags(0x2, None), 0);
    assert_eq!(net_flags(0x2, Some(false)), 0x40);
    assert_eq!(net_flags(0x2, Some(true)), 0xC0);
    // An override takes the function's it overrides.
    assert_eq!(net_flags(0xC2, None), 0xC0);
    assert_eq!(net_flags(0x42, None), 0x40);
}

#[test]
fn array_count_gives_an_array_size() {
    use usagi_compiler::variable_headers;
    let headers = |declaration: &str| {
        let program = usagi_core::parse_program(&format!(
            "class A extends Object;
{declaration}
"
        ))
        .expect("it parses")
        .program;
        let ProgramStatement::VarDeclaration(v) = &program.statements[1].data else {
            panic!("no var");
        };
        let count = |n: &str| match n {
            "Tags" => Some(8),
            "One" => Some(1),
            _ => None,
        };
        variable_headers("A", &v.data, |_| None, count, |_| false).map_err(|e| e.to_string())
    };
    assert_eq!(
        headers("var int Floors[ArrayCount(Tags)];").unwrap()[0].array_dim,
        8
    );
    let e = headers("var int Rest[ArrayCount(One)];").unwrap_err();
    assert!(e.contains("ArrayCount argument is not an array"), "{e}");
    let e = headers("var int Gone[ArrayCount(Nope)];").unwrap_err();
    assert!(
        e.contains("Bad or missing expression in 'ArrayCount'"),
        "{e}"
    );
}
