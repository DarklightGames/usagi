// Tests for the lints that look at other classes.
use std::path::PathBuf;
use usagi_core::project_lint;
use usagi_core::{Applicability, ClassId, Lint, Origin, Project, parse_program};

fn project(sources: &[&str]) -> Project {
    let files = sources
        .iter()
        .enumerate()
        .map(|(i, source)| {
            let origin = Origin {
                root: 0,
                package: None,
                path: PathBuf::from(format!("{:03}.uc", i)),
            };
            (origin, parse_program(source).unwrap().symbols)
        })
        .collect();
    Project::build(files)
}

const OBJECT: &str = "class Object;\nvar int Flags;\nconst LIMIT = 3;\nenum EColor { C_Red };\n";
const ACTOR: &str = "class Actor extends Object;\nvar float Health;\nvar int Slots[4];\n";

/// The `(line, name)` of each undeclared property in the last source's
/// `defaultproperties`, with the others in the project.
fn undeclared(sources: &[&str]) -> Vec<(usize, String)> {
    let p = project(sources);
    let last = sources.last().unwrap();
    let class = p.classes().last().unwrap();
    project_lint::lint(&p, class, last)
        .into_iter()
        .filter(|e| e.lint == Some(Lint::UndeclaredDefaultProperty))
        .map(|e| {
            assert_eq!(e.lint, Some(Lint::UndeclaredDefaultProperty));
            assert!(e.fix.is_none());
            (
                e.span.line.unwrap(),
                last[e.span.start..e.span.end].to_string(),
            )
        })
        .collect()
}

#[test]
fn a_property_nobody_declares() {
    let pawn = "class Pawn extends Actor;\n\
        var int Own;\n\
        defaultproperties\n\
        {\n\
        \x20   Own=1\n\
        \x20   health=2\n\
        \x20   Flags=3\n\
        \x20   Slots(1)=4\n\
        \x20   Typo=5\n\
        \x20   Typo2(0)=6\n\
        }\n";
    assert_eq!(
        undeclared(&[OBJECT, ACTOR, pawn]),
        [(9, "Typo".to_string()), (10, "Typo2".to_string())]
    );
}

#[test]
fn the_message_names_the_property_and_the_class() {
    let p = project(&[
        OBJECT,
        "class Pawn extends Object;\ndefaultproperties\n{\n    Nope=1\n}\n",
    ]);
    let class = p.class("pawn").unwrap();
    let errors = project_lint::check(&p, class);
    assert_eq!(errors.len(), 1);
    assert_eq!(
        errors[0].message,
        "`Nope` isn't declared in `Pawn` or any class it extends"
    );
    assert_eq!(
        errors[0].severity,
        Lint::UndeclaredDefaultProperty.severity()
    );
    // `check` leaves the line, as the parser does until the lines are known.
    assert_eq!(errors[0].span.line, None);
}

#[test]
fn only_what_is_known_not_to_exist_is_reported() {
    // Actor's parent isn't in the project, so what Pawn lacks may be Object's.
    let pawn = "class Pawn extends Actor;\ndefaultproperties\n{\n    Unknown=1\n}\n";
    assert_eq!(undeclared(&[ACTOR, pawn]), []);
    // A class that extends nothing in the project at all.
    let alone = "class Alone extends Gone;\ndefaultproperties\n{\n    Unknown=1\n}\n";
    assert_eq!(undeclared(&[alone]), []);
    // And the same class is reported once its parents are.
    assert_eq!(undeclared(&[OBJECT, ACTOR, pawn]).len(), 1);
}

#[test]
fn names_that_are_not_variables_are_not_this_lints_business() {
    // A const or an enum value isn't a property, but it is declared.
    let pawn = "class Pawn extends Object;\ndefaultproperties\n{\n    LIMIT=1\n    C_Red=2\n}\n";
    assert_eq!(undeclared(&[OBJECT, pawn]), []);
}

#[test]
fn delegates_are_assigned_there_too() {
    let parent = "class Parent extends Object;\ndelegate bool OnKey(int Key);\n";
    let pawn = "class Pawn extends Parent;\n\
        defaultproperties\n\
        {\n\
        \x20   OnKey=Foo.Handler\n\
        \x20   OnNothing=Foo.Handler\n\
        }\n";
    assert_eq!(
        undeclared(&[OBJECT, parent, pawn]),
        [(5, "OnNothing".to_string())]
    );
}

#[test]
fn objects_and_other_statements_are_skipped() {
    let pawn = "class Pawn extends Object;\n\
        defaultproperties\n\
        {\n\
        \x20   Begin Object Class=Foo Name=Sub\n\
        \x20       NotAProperty=1\n\
        \x20   End Object\n\
        \x20   Nope=1\n\
        }\n";
    assert_eq!(undeclared(&[OBJECT, pawn]), [(7, "Nope".to_string())]);
}

#[test]
fn suppression_comments() {
    let pawn = "class Pawn extends Object;\n\
        // usagi: ignore-file[correctness]\n\
        defaultproperties\n\
        {\n\
        \x20   A=1 // usagi: ignore[C017]\n\
        \x20   // usagi: ignore[undeclared-default-property] a reason\n\
        \x20   B=1\n\
        \x20   // usagi: ignore[ALL]\n\
        \x20   C=1\n\
        \x20   // usagi: ignore[S]\n\
        \x20   D=1\n\
        }\n";
    // Naming the lint suppresses it; a category or `ALL` doesn't, as they
    // don't select it either.
    assert_eq!(
        undeclared(&[OBJECT, pawn]),
        [(9, "C".to_string()), (11, "D".to_string())]
    );
    let file = "class Pawn extends Object;\n// usagi: ignore-file[C017]\ndefaultproperties\n{\n    A=1\n}\n";
    assert_eq!(undeclared(&[OBJECT, file]), []);
}

#[test]
fn parsing_does_not_call_a_suppression_of_a_project_lint_unused() {
    let source = "class Pawn extends Object;\n\
        defaultproperties\n\
        {\n\
        \x20   // usagi: ignore[C017]\n\
        \x20   A=1\n\
        \x20   // usagi: ignore[S001]\n\
        \x20   B=1\n\
        }\n";
    let errors = parse_program(source).unwrap().errors;
    let lints: Vec<_> = errors.iter().filter_map(|e| e.lint).collect();
    // Only the ordinary lint's comment is judged, here.
    assert_eq!(lints, [Lint::UnusedSuppression]);
    assert!(errors[0].message.contains("S001"));
}

#[test]
fn a_class_with_nothing_to_report_costs_nothing() {
    let p = project(&[OBJECT]);
    let class: ClassId = p.class("Object").unwrap();
    // Only its unused variable, `Flags`, and const, `LIMIT`.
    let errors = project_lint::lint(&p, class, OBJECT);
    let lints: Vec<_> = errors.iter().filter_map(|e| e.lint).collect();
    assert_eq!(lints, [Lint::UnusedVariable, Lint::UnusedConst]);
}

// S018 non-exhaustive-switch, and the typing it rests on.

/// The `(line, message)` of each non-exhaustive `switch` in the last source.
fn switches(sources: &[&str]) -> Vec<(usize, String)> {
    let p = project(sources);
    let last = sources.last().unwrap();
    let class = p.classes().last().unwrap();
    project_lint::lint(&p, class, last)
        .into_iter()
        .filter(|e| e.lint == Some(Lint::NonExhaustiveSwitch))
        .map(|e| (e.span.line.unwrap(), e.message))
        .collect()
}

const COLORS: &str = "class Object;\n\
    enum EColor { C_Red, C_Green, C_Blue };\n\
    struct Pair { var EColor First; var EColor Second[2]; };\n";

/// A class `Holder` with state to switch on.
const HOLDER: &str = "class Holder extends Object;\n\
    var EColor Color;\n\
    var EColor Palette[3];\n\
    var array<EColor> Many;\n\
    var Pair Both;\n\
    var int Count;\n\
    var byte Raw;\n\
    var Mystery Odd;\n\
    function Nada() {}\n\
    function EColor Pick() { return C_Red; }\n\
    static function EColor Make() { return C_Red; }\n";

/// A class `Foo` that extends `Holder`, with `body` as the body of `F`.
fn foo(body: &str) -> String {
    format!(
        "class Foo extends Holder;\nvar Holder Other;\nfunction F(EColor Arg)\n{{\n    local EColor Local;\n{}\n}}\n",
        body
    )
}

#[test]
fn a_switch_that_misses_values() {
    let source = foo(
        "    switch (Color)\n    {\n        case C_Red:\n            break;\n        case C_Blue:\n            break;\n    }",
    );
    assert_eq!(
        switches(&[COLORS, HOLDER, &source]),
        [(
            6,
            "`switch` on `EColor` has no `default` and doesn't handle `C_Green`".to_string()
        )]
    );
}

#[test]
fn what_makes_a_switch_exhaustive() {
    let all = "    switch (Color)\n    {\n        case C_Red:\n        case C_Green:\n        case C_Blue:\n            break;\n    }";
    let qualified = "    switch (Color)\n    {\n        case EColor.C_Red:\n        case EColor.C_Green:\n        case c_BLUE:\n            break;\n    }";
    let with_default = "    switch (Color)\n    {\n        case C_Red:\n            break;\n        default:\n            break;\n    }";
    let only_default = "    switch (Color)\n    {\n        default:\n    }";
    for body in [all, qualified, with_default, only_default] {
        assert_eq!(switches(&[COLORS, HOLDER, &foo(body)]), [], "{}", body);
    }
    // No cases at all handles nothing.
    let none = "    switch (Color)\n    {\n    }";
    assert_eq!(
        switches(&[COLORS, HOLDER, &foo(none)]),
        [(
            6,
            "`switch` on `EColor` has no `default` and doesn't handle `C_Red`, `C_Green`, `C_Blue`"
                .to_string()
        )]
    );
}

#[test]
fn many_missing_values_are_not_all_listed() {
    let object = "class Object;\nenum EDay { D_1, D_2, D_3, D_4, D_5, D_6, D_7 };\nvar EDay Day;\n";
    let foo = "class Foo extends Object;\nfunction F()\n{\n    switch (Day)\n    {\n        case D_1:\n    }\n}\n";
    assert_eq!(
        switches(&[object, foo]),
        [(
            4,
            "`switch` on `EDay` has no `default` and doesn't handle `D_2`, `D_3`, `D_4`, `D_5`, `D_6` and 1 more".to_string()
        )]
    );
}

#[test]
fn the_type_of_the_subject() {
    let case = "        case C_Red:\n            break;\n    }";
    let each = |subject: &str| {
        let body = format!("    switch ({})\n    {{\n{}", subject, case);
        switches(&[COLORS, HOLDER, &foo(&body)]).len()
    };
    for subject in [
        // A name: a local, an argument, one of the class's or a parent's.
        "Local",
        "Arg",
        "Color",
        "Self.Color",
        "(Color)",
        // Other classes' members, and structs'.
        "Other.Color",
        "Both.First",
        "Other.Both.First",
        // Elements of arrays.
        "Palette[1]",
        "Many[0]",
        "Both.Second[1]",
        // What a function returns, and a cast.
        "Pick()",
        "Other.Pick()",
        "Self.Other.Make()",
        "EColor(Raw)",
        "EColor(Count + 1)",
        "Super.Color",
    ] {
        assert_eq!(each(subject), 1, "{}", subject);
    }
    for subject in [
        // Not an enum, or not known to be one.
        "Count",
        "Raw",
        "Count + 1",
        "Palette",
        "Many",
        "Nothing",
        "Other.Nothing",
        "Other.Count",
        "Pick",
        "Palette[1][2]",
        "Count[1]",
        "Both.Nothing",
        "Both.Second",
        "Count.X",
        "Both.First.X",
        "Other.Pick().X",
        "Other().Y",
        "Pick(1)()",
        "byte(Raw)",
        "Nothing()",
        "Nothing.Pick()",
        "Nothing[0]",
        "Both",
        "Nothing.Color",
        "Other.Nothing()",
        "Palette.Color",
        "Odd.X",
        "C_Red",
        "Nada()",
        "class<Holder>(Other)",
        "Both.First()",
        "1",
        "default.Color",
    ] {
        assert_eq!(each(subject), 0, "{}", subject);
    }
}

#[test]
fn a_label_that_isnt_known_to_be_a_value_says_nothing() {
    let wrap = |labels: &str| {
        foo(&format!(
            "    switch (Color)\n    {{\n        case C_Red:\n{}\n    }}",
            labels
        ))
    };
    let other_enum = "class Other extends Object;\nenum EShape { S_Round };\n";
    for labels in [
        "        case 1:",
        "        case Count:",
        "        case Nothing:",
        "        case S_Round:",
        "        case EShape.S_Round:",
        "        case EColor.Nothing:",
        "        case Other.C_Green:",
        "        case Pick():",
        "        case Pair.First:",
        "        case EColor.C_Red.X:",
    ] {
        let source = wrap(labels);
        assert_eq!(
            switches(&[COLORS, HOLDER, other_enum, &source]),
            [],
            "{}",
            labels
        );
    }
}

#[test]
fn a_chain_that_isnt_known_says_nothing() {
    // `Holder`'s parent isn't in the project, so `Color` can't be typed.
    let source = foo("    switch (Color)\n    {\n    }");
    assert_eq!(switches(&[HOLDER, &source]), []);
}

#[test]
fn enums_declared_in_other_classes() {
    // The enum is in a class that neither extends the other.
    let shapes = "class Shapes extends Object;\nenum EShape { S_Round, S_Square };\n";
    let user = "class User extends Object;\nvar Shapes.EShape Shape;\nfunction F()\n{\n    switch (Shape)\n    {\n        case S_Round:\n    }\n}\n";
    // The type is written `Shapes.EShape`, and `User` doesn't extend
    // `Shapes`: the labels are still its values (UCC finds them, as it does
    // for a class that only `dependson`s the one with the enum).
    assert_eq!(
        switches(&[COLORS, shapes, user]),
        [(
            5,
            "`switch` on `EShape` has no `default` and doesn't handle `S_Square`".to_string()
        )]
    );
    let qualified = user.replace("case S_Round:", "case Shapes.EShape.S_Round:");
    assert_eq!(switches(&[COLORS, shapes, &qualified]), []);
    // A subclass of the one declaring the enum sees it.
    let child = "class Child extends Shapes;\nvar EShape Shape;\nfunction F()\n{\n    switch (Shape)\n    {\n        case S_Round:\n    }\n}\n";
    assert_eq!(
        switches(&[COLORS, shapes, child]),
        [(
            5,
            "`switch` on `EShape` has no `default` and doesn't handle `S_Square`".to_string()
        )]
    );
}

#[test]
fn switches_in_states_and_state_code() {
    let source = "class Foo extends Holder;\n\
        state Busy\n\
        {\n\
        \x20   function G()\n\
        \x20   {\n\
        \x20       switch (Color) { case C_Red: }\n\
        \x20   }\n\
        Begin:\n\
        \x20   switch (Pick()) { case C_Red: }\n\
        }\n";
    let found = switches(&[COLORS, HOLDER, source]);
    assert_eq!(found.iter().map(|f| f.0).collect::<Vec<_>>(), [6, 9]);
}

#[test]
fn a_switch_can_be_suppressed_by_naming_it() {
    let body = "    // usagi: ignore[S018]\n    switch (Color) { case C_Red: }\n    switch (Color) { case C_Red: }\n    // usagi: ignore[suspicious]\n    switch (Color) { case C_Red: }";
    assert_eq!(
        switches(&[COLORS, HOLDER, &foo(body)])
            .iter()
            .map(|f| f.0)
            .collect::<Vec<_>>(),
        [8, 10]
    );
}

#[test]
fn an_enum_of_a_struct_of_a_class_the_switching_class_only_depends_on() {
    // `var struct Error { var EKind Type; } Last;` in a class that is not a
    // parent, a local of the struct written `Maker.Error`, and labels that
    // are the enum's values, as in the construction menus of a game.
    let maker = "class Maker extends Object;\n\
        enum EKind { K_None, K_Busy, K_Full, K_Dead };\n\
        var struct Error\n{\n    var EKind Type;\n    var string Text;\n} Last;\n";
    let menu = "class Menu extends Object\n    dependson(Maker);\n\
        function F()\n{\n    local Maker.Error E;\n\
        \x20   switch (E.Type)\n    {\n        case K_Busy:\n            break;\n        case K_Full:\n            break;\n    }\n}\n";
    assert_eq!(
        switches(&[COLORS, maker, menu]),
        [(
            6,
            "`switch` on `EKind` has no `default` and doesn't handle `K_None`, `K_Dead`"
                .to_string()
        )]
    );
    let covered = menu.replace(
        "case K_Full:",
        "case K_Full:\n        case K_None:\n        case K_Dead:",
    );
    assert_eq!(switches(&[COLORS, maker, &covered]), []);
}

// S019 could-be-static.

/// The names of the functions in the last source that could be static.
fn statics(sources: &[&str]) -> Vec<String> {
    let p = project(sources);
    let last = sources.last().unwrap();
    let class = p.classes().last().unwrap();
    project_lint::lint(&p, class, last)
        .into_iter()
        .filter(|e| e.lint == Some(Lint::CouldBeStatic))
        .map(|e| last[e.span.start..e.span.end].to_string())
        .collect()
}

const BASE: &str = "class Base extends Object;\n\
    var int Count;\n\
    const LIMIT = 3;\n\
    static function int Twice(int X) { return X * 2; }\n\
    function Touch() {}\n\
    function Virtual() {}\n\
    event Hook() {}\n\
    native function Nat();\n";

#[test]
fn functions_that_use_no_object() {
    let child = "class Child extends Base;\n\
        var int Own;\n\
        function Pure(int A) { local int L; L = A + LIMIT; return; }\n\
        function CallsStatic(int A) { Twice(A); Default.Count = 1; Static.Twice(1); }\n\
        function UsesOwn() { Own = 1; }\n\
        function UsesInherited() { Count = 1; }\n\
        function ReadsInherited(int A) { A = Count; }\n\
        function CallsInstance() { Touch(); }\n\
        function CallsSelf() { Self.Touch(); }\n\
        function UsesSelf() { Foo(Self); }\n\
        function CallsSuper() { Super.Virtual(); }\n\
        function Virtual() {}\n\
        function UnknownName() { Mystery(); }\n\
        function Pure2() { Pure(1); }\n\
        static function AlreadyStatic() {}\n\
        event Fired() {}\n\
        exec function Console() {}\n\
        native function Nat2();\n\
        function Foo(Object O) {}\n\
        function Assigned() {}\n\
        function Setup() { Handler = Assigned; }\n\
        var delegate Handler;\n\
        delegate OnX() {}\n\
        state S { function InState() {} }\n";
    assert_eq!(
        statics(&[OBJECT, BASE, child]),
        ["Pure", "CallsStatic", "UnknownName", "Foo"]
    );
}

#[test]
fn could_be_static_needs_the_whole_chain() {
    // The parent isn't in the project: `Mystery` might be an inherited variable.
    let orphan = "class Orphan extends Missing;\nfunction F() { Mystery(); }\n";
    assert!(statics(&[OBJECT, orphan]).is_empty());
    // An overridden function can't change its signature, nor can the one it overrides.
    let parent = "class P extends Object;\nfunction F() {}\nfunction G() {}\n";
    let child = "class C extends P;\nfunction F() {}\n";
    assert_eq!(statics(&[OBJECT, parent, child]), Vec::<String>::new());
    assert_eq!(statics(&[OBJECT, parent]), ["F", "G"]);
    // A replicated function needs an object.
    let net = "class N extends Object;\nreplication { reliable if (Role == ROLE_Authority) F; }\nfunction F() {}\n";
    assert!(statics(&[OBJECT, net]).is_empty());
    // A suppression comment works as for other project lints.
    let quiet = "class Q extends Object;\n// usagi: ignore[S019]\nfunction F() {}\n";
    assert!(statics(&[OBJECT, quiet]).is_empty());
}

/// The `(name, message)` of each C018 problem in the class named `class`.
fn actor_references(p: &Project, class: &str) -> Vec<(String, String)> {
    let class = p.class(class).unwrap();
    let table = p.table(class);
    project_lint::check(p, class)
        .into_iter()
        .filter(|e| e.lint == Some(Lint::ActorReferenceInObject))
        .map(|e| {
            assert_eq!(e.severity, Lint::ActorReferenceInObject.severity());
            let name = table
                .iter()
                .find(|(_, s)| s.span.start == e.span.start)
                .map(|(_, s)| s.name.as_str().to_string())
                .expect("the span is a variable's");
            (name, e.message)
        })
        .collect()
}

fn names(found: Vec<(String, String)>) -> Vec<String> {
    found.into_iter().map(|(name, _)| name).collect()
}

const FOO_ACTOR: &str = "class FooActor extends Actor;\n";

#[test]
fn an_object_that_holds_an_actor() {
    let bar = "class BarObject extends Object;\n\
        var FooActor MyCoolFoo;\n\
        var Actor Plain, Second;\n\
        var array<FooActor> Many;\n\
        var FooActor Fixed[2];\n\
        var array< array<Actor> > Nested;\n\
        var class<FooActor> FooClass;\n\
        var Object Other;\n\
        var int Count;\n\
        var EColor Color;\n\
        var Unknown Mystery;\n\
        function F() { local FooActor L; }\n";
    let p = project(&[OBJECT, ACTOR, FOO_ACTOR, bar]);
    let found = actor_references(&p, "BarObject");
    assert_eq!(
        found[0].1,
        "`MyCoolFoo` in `BarObject`, which isn't an actor, holds a reference to an actor \
         (`FooActor`): the garbage collector can crash the game on it"
    );
    assert_eq!(
        names(found),
        ["MyCoolFoo", "Plain", "Second", "Many", "Fixed", "Nested"]
    );
}

#[test]
fn an_actor_may_hold_an_actor() {
    let p = project(&[
        OBJECT,
        ACTOR,
        FOO_ACTOR,
        "class Baz extends FooActor;\nvar Actor A;\n",
    ]);
    assert!(actor_references(&p, "Baz").is_empty());
    // A class whose parents aren't all known may be an actor.
    let p = project(&[
        OBJECT,
        ACTOR,
        "class Orphan extends Missing;\nvar Actor A;\n",
    ]);
    assert!(actor_references(&p, "Orphan").is_empty());
    // Without `Actor` in the project, nothing is an actor.
    let p = project(&[OBJECT, "class Lone extends Object;\nvar Lone L;\n"]);
    assert!(actor_references(&p, "Lone").is_empty());
}

#[test]
fn an_actor_in_a_struct() {
    let bar = "class BarObject extends Object;\n\
        struct Inner { var int N; var FooActor Foo; };\n\
        struct Outer { var float F; var array<Inner> Inners; };\n\
        struct Safe { var int N; var enum ELocal { L_A } E; };\n\
        struct Loop1 { var Loop2 L; };\n\
        struct Loop2 { var Loop1 L; var Safe S; };\n\
        var Inner I;\n\
        var Outer O;\n\
        var Safe S;\n\
        var Loop1 L;\n";
    let p = project(&[OBJECT, ACTOR, FOO_ACTOR, bar]);
    let found = actor_references(&p, "BarObject");
    assert_eq!(names(found.clone()), ["I", "O"]);
    assert!(found[1].1.contains("(`FooActor`) (through `Inners.Foo`)"));
    // A struct declared in a parent class.
    let p = project(&[
        OBJECT,
        ACTOR,
        FOO_ACTOR,
        bar,
        "class Sub extends BarObject;\nvar Inner I;\n",
    ]);
    assert_eq!(names(actor_references(&p, "Sub")), ["I"]);
}

#[test]
fn the_engines_actor_is_preferred() {
    let file = |package: &str, path: &str, source: &str| {
        let origin = Origin {
            root: 0,
            package: Some(package.to_string()),
            path: PathBuf::from(path),
        };
        (origin, parse_program(source).unwrap().symbols)
    };
    let p = Project::build(vec![
        file("Core", "a.uc", OBJECT),
        // A class named `Actor` in another package, found first.
        file("Aaa", "b.uc", "class Actor extends Object;\n"),
        file("Engine", "c.uc", ACTOR),
        file(
            "Mod",
            "d.uc",
            "class Bar extends Object;\nvar Engine.Actor A;\nvar Aaa.Actor B;\n",
        ),
    ]);
    assert_eq!(names(actor_references(&p, "Bar")), ["A"]);
}

#[test]
fn an_actor_reference_can_be_suppressed() {
    let bar = "class BarObject extends Object;\n\
        var Actor A; // usagi: ignore[C018]\n\
        var Actor B;\n";
    let p = project(&[OBJECT, ACTOR, bar]);
    let class = p.class("BarObject").unwrap();
    let lines: Vec<usize> = project_lint::lint(&p, class, bar)
        .iter()
        .filter(|e| e.lint == Some(Lint::ActorReferenceInObject))
        .map(|e| e.span.line.unwrap())
        .collect();
    assert_eq!(lines, [3]);
}

const HELPERS: &str = "class Helpers extends Object;\n\
    struct SPoint { var int X; };\n\
    var Helpers Next;\n\
    var int Ints[2];\n\
    var Helpers Many[2];\n\
    function Fill(out Helpers H, Helpers In) {}\n\
    function Take(Helpers H) { local int L; }\n\
    static function Helpers Make() { return None; }\n\
    function Helpers Self2() { return self; }\n\
    delegate OnDone(Helpers H);\n";

/// The `(line, text)` of each C019 read in the last source's class.
fn unassigned(sources: &[&str]) -> Vec<(usize, String)> {
    let p = project(sources);
    let last = sources.last().unwrap();
    let class = p.classes().last().unwrap();
    project_lint::lint(&p, class, last)
        .into_iter()
        .filter(|e| e.lint == Some(Lint::UnassignedObjectLocal))
        .map(|e| {
            assert_eq!(e.severity, Lint::UnassignedObjectLocal.severity());
            (
                e.span.line.unwrap(),
                last[e.span.start..e.span.end].to_string(),
            )
        })
        .collect()
}

/// [`unassigned`] for a class extending `Helpers` whose only function has
/// `body`, with `locals` declared first; lines count from the body's first.
fn unassigned_in(locals: &str, body: &str) -> Vec<(usize, String)> {
    let source = format!(
        "class T extends Helpers;\nfunction F()\n{{\n{}\n{}\n}}\n",
        locals, body
    );
    unassigned(&[OBJECT, HELPERS, &source])
        .into_iter()
        .map(|(line, text)| (line - 3 - locals.lines().count(), text))
        .collect()
}

fn found(reads: &[(usize, &str)]) -> Vec<(usize, String)> {
    reads.iter().map(|&(l, t)| (l, t.to_string())).collect()
}

#[test]
fn a_local_that_nothing_assigns() {
    let p = project(&[
        OBJECT,
        HELPERS,
        "class T extends Helpers;\nfunction F()\n{\n    local Helpers H;\n    H.Take(None);\n}\n",
    ]);
    let class = p.class("T").unwrap();
    let errors: Vec<_> = project_lint::check(&p, class)
        .into_iter()
        .filter(|e| e.lint == Some(Lint::UnassignedObjectLocal))
        .collect();
    assert_eq!(errors.len(), 1);
    assert_eq!(
        errors[0].message,
        "`H` is always `None` here: nothing can have assigned it"
    );
    assert_eq!(
        unassigned_in(
            "local Helpers H, G;\nlocal class<Helpers> C;\nlocal int I;\nlocal SPoint S;\nlocal Helpers Arr[2];\nlocal array<Helpers> Dyn;",
            "if (H == None) {}\nI = I + 1;\nTake(H);\nTake(C.default.Next);\nS.X = I;\nTake(Arr[0]);\nTake(Dyn[0]);\nG = H;\nTake(G);",
        ),
        found(&[(1, "H"), (3, "H"), (4, "C"), (8, "H")])
    );
}

#[test]
fn assignments_that_reach_a_read() {
    assert!(unassigned_in("local Helpers H;", "H = Make();\nTake(H);\nH.Take(H);").is_empty());
    // The value is worked out before it's assigned, and anything else on
    // the left is a read.
    assert_eq!(
        unassigned_in(
            "local Helpers H, G;",
            "H = H.Self2();\nG.Next = H;\n(H) = None;\n"
        ),
        found(&[(1, "H"), (2, "G")])
    );
    // Code after `return` is never run.
    assert!(unassigned_in("local Helpers H;", "return;\nTake(H);").is_empty());
}

#[test]
fn out_arguments() {
    // `Fill` assigns its first argument, not its second; `Take` assigns none.
    assert_eq!(
        unassigned_in(
            "local Helpers A, B, C, D;",
            "Fill(A, B);\nTake(A);\nTake(B);\nTake(C);\nTake(C);\nFill(D, D);"
        ),
        found(&[(1, "B"), (3, "B"), (4, "C"), (5, "C"), (6, "D")])
    );
    // A call on an object, and arguments past the last one.
    assert_eq!(
        unassigned_in(
            "local Helpers A, B, O;",
            "O = Make();\nO.Fill(A, None);\nTake(A);\nO.Take(B);\nTake(None, B);\nTake(, B);"
        ),
        found(&[(4, "B"), (5, "B"), (6, "B")])
    );
    // `static.F` is the class's own; `class'X'.static.F` isn't looked up.
    assert_eq!(
        unassigned_in(
            "local Helpers A, B;",
            "static.Take(A);\nclass'Helpers'.static.Fill(B);\nTake(B);"
        ),
        found(&[(1, "A")])
    );
    // A call whose function can't be found may assign anything it's given:
    // on a static array, a struct or a name nobody declares.
    assert!(
        unassigned_in(
            "local Helpers A, B, C;\nlocal SPoint S;",
            "Many.Fill(A);\nTake(A);\nS.Fill(B);\nTake(B);\nNobody.Fill(C);\nTake(C);"
        )
        .is_empty()
    );
    // A call whose function can't be found may assign anything it's given.
    assert!(
        unassigned_in(
            "local Helpers A, B, C, D, E, F2;\nlocal int N;",
            "Many[0](D);\nTake(D);\nself(E);\nTake(E);\nMystery(A);\nTake(A);\nN.Fill(B);\nTake(B);\nInts[0].Fill(C);\nTake(C);\nSuper.Take(D);\nTake(D);\nNext.Mystery(E);\nTake(E);\nMake()(F2);\nTake(F2);"
        )
        .is_empty()
    );
    // A cast is not a call, to a class, a struct or an enum; but a function
    // of that name is called.
    assert_eq!(
        unassigned_in(
            "local Helpers A;\nlocal Object O;\nlocal int N;",
            "O = Helpers(A);\nN = SPoint(A);\nN = EColor(A);\nTake(A);"
        ),
        found(&[(1, "A"), (2, "A"), (3, "A"), (4, "A")])
    );
    assert!(
        unassigned(&[
            OBJECT,
            HELPERS,
            "class T extends Helpers;\nfunction Helpers(out Object O) {}\nfunction F() { local Object A; Helpers(A); Take(A); }\n",
        ])
        .is_empty()
    );
    // `global.F` and delegates.
    assert_eq!(
        unassigned_in("local Helpers A, B;", "global.Take(A);\nOnDone(B);"),
        found(&[(1, "A"), (2, "B")])
    );
}

#[test]
fn functions_declared_in_the_class_and_its_states() {
    let source = "class T extends Helpers;\n\
        function Mine(out Helpers H) {}\n\
        function Theirs(Helpers H) {}\n\
        function F()\n\
        {\n\
        \x20   local Helpers A, B;\n\
        \x20   Mine(A);\n\
        \x20   Theirs(A);\n\
        \x20   Theirs(B);\n\
        }\n\
        state S\n\
        {\n\
        \x20   function InState(out Helpers H) {}\n\
        \x20   function G() { local Helpers C; InState(C); Take(C); }\n\
        }\n";
    assert_eq!(unassigned(&[OBJECT, HELPERS, source]), found(&[(9, "B")]));
}

#[test]
fn branches_join() {
    let locals = "local Helpers H;\nlocal bool B;";
    assert!(unassigned_in(locals, "if (B) H = Make();\nTake(H);").is_empty());
    assert!(
        unassigned_in(
            locals,
            "if (B) {} else if (B) {} else H = Make();\nTake(H);"
        )
        .is_empty()
    );
    assert!(unassigned_in(locals, "if (B) {} else if (B) H = Make();\nTake(H);").is_empty());
    assert!(unassigned_in(locals, "if (B) return; else H = Make();\nTake(H);").is_empty());
    assert_eq!(
        unassigned_in(
            locals,
            "if (B);\nif (B) Take(H); else Take(H);\nif (B) {}\nTake(H);"
        ),
        found(&[(2, "H"), (2, "H"), (4, "H")])
    );
    assert_eq!(
        unassigned_in(
            locals,
            "if (B) Take(H);\nelse if (B) Take(H);\nelse return;\nTake(H);"
        ),
        found(&[(1, "H"), (2, "H"), (4, "H")])
    );
}

#[test]
fn loops_carry_assignments_round() {
    let locals = "local Helpers Best, H, Prev;\nlocal int I;";
    // The best-candidate idiom: the assignment reaches the read by the loop.
    assert!(
        unassigned_in(
            locals,
            "for (I = 0; I < 3; I++) { if (Best == None) Best = Make(); }"
        )
        .is_empty()
    );
    assert!(unassigned_in(locals, "while (I < 3) { Take(Prev); Prev = Make(); I++; }").is_empty());
    assert!(unassigned_in(locals, "do { Take(Prev); Prev = Make(); } until (I > 3);").is_empty());
    assert!(unassigned_in(locals, "for (;;) { Take(Prev); Prev = Make(); }").is_empty());
    // A loop that never assigns.
    assert_eq!(
        unassigned_in(
            locals,
            "for (I = 0; I < 3; I++) Take(H);\nwhile (H != None) {}\ndo Take(H); until (I > 3);"
        ),
        found(&[(1, "H"), (2, "H"), (3, "H")])
    );
    // `break` leaves the loop with its state; `continue` goes round.
    assert!(unassigned_in(locals, "while (I < 3) { H = Make(); break; }\nTake(H);").is_empty());
    assert!(
        unassigned_in(
            locals,
            "for (I = 0; I < 3; I++) { Take(Prev); if (I > 0) { Prev = Make(); continue; } }"
        )
        .is_empty()
    );
    assert!(
        unassigned_in(
            locals,
            "do { Take(Prev); if (I > 0) { Prev = Make(); continue; } } until (I > 3);"
        )
        .is_empty()
    );
    assert!(
        unassigned_in(
            locals,
            "while (I < 3) { Take(Prev); if (I > 0) { Prev = Make(); continue; } }"
        )
        .is_empty()
    );
    // Outside a loop, `break` and `continue` lead nowhere.
    assert!(unassigned_in(locals, "break;\nTake(H);\ncontinue;\nTake(H);").is_empty());
}

#[test]
fn foreach_assigns_its_variables() {
    let locals = "local Helpers H, G;\nlocal Actor A;\nlocal vector V;";
    assert!(
        unassigned_in(
            locals,
            "foreach AllObjects(class'Helpers', H) Take(H);\nTake(H);"
        )
        .is_empty()
    );
    assert!(
        unassigned_in(
            locals,
            "foreach (Next.AllObjects(class'Helpers', H, V)) { if (G == None) G = H; }\nTake(G);"
        )
        .is_empty()
    );
    assert_eq!(
        unassigned_in(locals, "foreach AllObjects(class'Helpers', H) Take(G);"),
        found(&[(1, "G")])
    );
}

#[test]
fn switches_fall_through() {
    let locals = "local Helpers H;\nlocal int I;";
    // Without a default, the switch may run no case.
    assert_eq!(
        unassigned_in(
            locals,
            "switch (I) { case 0: H = Make(); break; }\nTake(H);"
        ),
        Vec::<(usize, String)>::new()
    );
    assert_eq!(
        unassigned_in(
            locals,
            "switch (I) { case 0: Take(H); case 1: H = Make(); default: Take(H); }"
        ),
        found(&[(1, "H")])
    );
    assert_eq!(
        unassigned_in(
            locals,
            "switch (I) { case 0: return; default: break; }\nTake(H);"
        ),
        found(&[(2, "H")])
    );
    // `continue` in a switch goes round the loop around it.
    assert!(
        unassigned_in(
            locals,
            "while (I < 3) { Take(H); switch (I) { case 0: H = Make(); continue; } return; }"
        )
        .is_empty()
    );
}

#[test]
fn expressions_are_looked_into() {
    let locals = "local Helpers H;\nlocal class<Helpers> C;\nlocal Object O;";
    assert_eq!(
        unassigned_in(
            locals,
            "O = new(H) C;\nO = new C;\nO = new class'Helpers';\nO = Helpers(H);\nO = (H);\nO = H.Next.default.Next;\nO = H.static.Make();\nO = default.Next;\nO = static.Make();"
        ),
        found(&[
            (1, "H"),
            (1, "C"),
            (2, "C"),
            (4, "H"),
            (5, "H"),
            (6, "H"),
            (7, "H")
        ])
    );
}

#[test]
fn unassigned_locals_need_their_types() {
    // Any type may be a struct or an enum of the missing parent, even one
    // with a class's name.
    let orphan = "class Orphan extends Missing;\n\
        function F() { local Thing T; local Orphan O; T.X(); O.X(); }\n";
    assert!(unassigned(&[OBJECT, orphan]).is_empty());
    // A type nobody declares.
    let lost = "class Lost extends Object;\nfunction F() { local Nowhere N; N.X(); }\n";
    assert!(unassigned(&[OBJECT, lost]).is_empty());
}

#[test]
fn functions_with_goto_are_not_looked_at() {
    for body in [
        "goto 'L';\nL:\nTake(H);",
        "if (I > 0) { L: Take(H); } else Take(H);",
        "while (I > 0) L: Take(H);",
        "for (;;) { L: Take(H); }",
        "do { L: Take(H); } until (I > 0);",
        "foreach AllObjects(class'Helpers', G) { L: Take(H); }",
        "switch (I) { case 0: L: Take(H); }",
    ] {
        assert!(
            unassigned_in("local Helpers H, G;\nlocal int I;", body).is_empty(),
            "{}",
            body
        );
    }
    // The same without the label.
    assert_eq!(
        unassigned_in(
            "local Helpers H;\nlocal int I;",
            "switch (I) { case 0: Take(H); }"
        ),
        found(&[(1, "H")])
    );
}

/// The `(line, text)` of each problem of `lint` in the last source's class.
fn problems_of(lint: Lint, sources: &[&str]) -> Vec<(usize, String)> {
    let p = project(sources);
    let last = sources.last().unwrap();
    let class = p.classes().last().unwrap();
    project_lint::lint(&p, class, last)
        .into_iter()
        .filter(|e| e.lint == Some(lint))
        .map(|e| {
            assert_eq!(e.severity, lint.severity());
            (
                e.span.line.unwrap(),
                last[e.span.start..e.span.end].to_string(),
            )
        })
        .collect()
}

#[test]
fn a_bool_local_tested_where_nothing_assigns_it() {
    let source = "class T extends Helpers;\n\
        function GetFlag(out bool B) {}\n\
        function F()\n\
        {\n\
        \x20   local bool bFound, bSet, bOut, bUsed;\n\
        \x20   local int I;\n\
        \x20   if (bFound) {}\n\
        \x20   if (!bFound && I > 0 || bFound) {}\n\
        \x20   while (bFound) {}\n\
        \x20   bSet = true;\n\
        \x20   if (bSet) {}\n\
        \x20   GetFlag(bOut);\n\
        \x20   if (bOut) {}\n\
        \x20   I = int(bUsed);\n\
        \x20   for (I = 0; I < 3; I++) { if (bUsed) {} bUsed = true; }\n\
        }\n";
    assert_eq!(
        problems_of(Lint::UnassignedBoolCondition, &[OBJECT, HELPERS, source]),
        found(&[(7, "bFound"), (8, "bFound"), (8, "bFound"), (9, "bFound")])
    );
    let p = project(&[OBJECT, HELPERS, source]);
    let errors = project_lint::check(&p, p.class("T").unwrap());
    let message = &errors
        .iter()
        .find(|e| e.lint == Some(Lint::UnassignedBoolCondition))
        .unwrap()
        .message;
    assert_eq!(
        message,
        "`bFound` is always `False` here: nothing can have assigned it"
    );
    // An object local isn't a `bool`, nor the other way round.
    assert!(problems_of(Lint::UnassignedObjectLocal, &[OBJECT, HELPERS, source]).is_empty());
}

const HOOKS: &str = "class Hooks extends Object;\n\
    function Hook(out int X) {}\n\
    function int Answer(out int X) { return 0; }\n\
    function Overridden(out int X) { Log(1); }\n\
    delegate OnEvent(out int X);\n";

#[test]
fn out_arguments_a_function_never_uses() {
    let source = "class T extends Hooks;\n\
        function Lost(out int Result, out int Used, int Plain) { Log(Plain); Used = 1; }\n\
        function ReadOnly(out int X) { Log(X); }\n\
        function Overridden(out int X) { Log(2); }\n\
        event Fired(out int X) { Log(3); }\n\
        function Handler(out int X) { Log(4); }\n\
        function Coded(out int X) { Log(5); }\n\
        function Inherited(out int X) { Log(6); }\n\
        function Setup() { OnEvent = Coded; }\n\
        state S { function InState(out int X) { Log(7); } }\n\
        defaultproperties\n\
        {\n\
        \x20   OnEvent=Handler\n\
        }\n";
    let child = "class Child extends T;\ndefaultproperties\n{\n    OnEvent=Inherited\n}\n";
    let p = project(&[OBJECT, HOOKS, source, child]);
    let class = p.class("T").unwrap();
    let errors: Vec<_> = project_lint::check(&p, class)
        .into_iter()
        .filter(|e| e.lint == Some(Lint::UnassignedOutArgument))
        .collect();
    assert_eq!(errors.len(), 1);
    assert_eq!(
        errors[0].message,
        "`Result` is an `out` argument, but `Lost` never uses it"
    );
    // Hooks that do nothing, or only return a literal, are for overriding;
    // without its override, `Overridden` is reported.
    assert_eq!(
        problems_of(Lint::UnassignedOutArgument, &[OBJECT, HOOKS]),
        found(&[(4, "X")])
    );
    // A class whose parents aren't all known may override anything.
    let orphan = "class Orphan extends Missing;\nfunction Lost(out int X) { Log(1); }\n";
    assert!(problems_of(Lint::UnassignedOutArgument, &[OBJECT, orphan]).is_empty());
}

#[test]
fn a_default_given_as_an_out_argument() {
    let base = "class Base extends Object;\n\
        var int Count;\n\
        var int Slots[4];\n\
        var T Other;\n\
        function Fill(out int X, int Y) {}\n";
    let source = "class T extends Base;\n\
        static function Take(out int X) {}\n\
        function F(T Other)\n\
        {\n\
        \x20   Fill(default.Count, 1);\n\
        \x20   Fill(Count, default.Count);\n\
        \x20   Fill(Other.default.Count, 1);\n\
        \x20   Fill(default.Slots[1], 1);\n\
        \x20   Take(default.Count);\n\
        \x20   Unknown(default.Count);\n\
        \x20   global.Fill(default.Count, 1);\n\
        \x20   Other.Fill(default.Count, 1);\n\
        \x20   Fill(default.Other.Count, 1);\n\
        }\n";
    assert_eq!(
        problems_of(Lint::DefaultAsOutArgument, &[OBJECT, base, source]),
        found(&[
            (5, "default.Count"),
            (7, "Other.default.Count"),
            (8, "default.Slots[1]"),
            (9, "default.Count"),
            (11, "default.Count"),
            (12, "default.Count"),
            (13, "default.Other.Count"),
        ])
    );
}

/// The `(line, text, message, whether it has a fix)` of each R019 problem in
/// the last source, with the others in the project.
fn redundant(sources: &[&str]) -> Vec<(usize, String, String, bool)> {
    let p = project(sources);
    let last = sources.last().unwrap();
    let class = p.classes().last().unwrap();
    project_lint::lint(&p, class, last)
        .into_iter()
        .filter(|e| e.lint == Some(Lint::RedundantDefaultProperty))
        .map(|e| {
            (
                e.span.line.unwrap(),
                last[e.span.start..e.span.end].to_string(),
                e.message,
                e.fix.is_some(),
            )
        })
        .collect()
}

const DEFAULTS_BASE: &str = "class Base;
var int Health, Armor;
var config int Volume;
var array<int> List;
var string Names[3];
defaultproperties
{
    Health=100
    Volume=5
    List=(1,2)
    Names(1)=\"b\"
}";

#[test]
fn lines_that_change_nothing() {
    let found = redundant(&[
        DEFAULTS_BASE,
        "class Child extends Base;
defaultproperties
{
    Health=100
    Armor=0
    Armor=0
    Volume=5
    Names(1)=\"b\" // the same
    Names(2)=\"c\"
    Nope=1
}",
    ]);
    assert_eq!(
        found,
        [
            (
                4,
                "Health=100".to_string(),
                "`Health` is already `100` without this line, inherited from `Base`".to_string(),
                true
            ),
            (
                5,
                "Armor=0".to_string(),
                "`Armor` is already `0` without this line, inherited from `Base`".to_string(),
                true
            ),
            (
                8,
                "Names(1)=\"b\"".to_string(),
                "`Names(1)` is already `\"b\"` without this line, inherited from `Base`"
                    .to_string(),
                false
            ),
        ]
    );
}

#[test]
fn lines_that_another_line_makes_redundant() {
    let found = redundant(&[
        DEFAULTS_BASE,
        "class Child extends Base;
defaultproperties
{
    List=(5,2)
    List(0)=5
    List(2)=\"\"
    List(3)=7
    Names(0)=\"\"|Armor=3
}",
    ]);
    let messages: Vec<(usize, &str, bool)> = found
        .iter()
        .map(|(line, _, message, fix)| (*line, message.as_str(), *fix))
        .collect();
    assert_eq!(
        messages,
        [
            // Each of the first two is redundant because of the other, so
            // only one is removed.
            (
                4,
                "`List` is already `(5,2,0,7)` without this line, set by another line",
                true
            ),
            (
                5,
                "`List(0)` is already `5` without this line, set by another line",
                false
            ),
            (
                6,
                "`List(2)` is already `0` without this line, added by the line for a later element",
                true
            ),
            // A line that shares its line with another isn't removed.
            (
                8,
                "`Names(0)` is already `\"\"` without this line, inherited from `Base`",
                false
            ),
        ]
    );
}

#[test]
fn a_class_with_no_parent_and_unknown_parents() {
    let found = redundant(&["class Object;
struct Point { var int X; };
var int A;
var name N;
var Object O;
var Point P;
defaultproperties
{
    A=0
    N=None
    O=None
    P=(X=0)
}"]);
    let messages: Vec<&str> = found
        .iter()
        .map(|(_, _, message, _)| message.as_str())
        .collect();
    assert_eq!(
        messages,
        [
            "`A` is already `0` without this line, its default",
            "`N` is already `None` without this line, its default",
            "`O` is already `None` without this line, its default",
            "`P` is already `()` without this line, its default",
        ]
    );
    // A parent that isn't in the project: nothing is known.
    assert!(
        redundant(&["class Child extends Base;\ndefaultproperties\n{\n    Health=100\n}"])
            .is_empty()
    );
    // No `defaultproperties`.
    assert!(redundant(&[DEFAULTS_BASE, "class Child extends Base;\n"]).is_empty());
}

/// A game's packages with `Engine.Actor`, whose `Health` is 100.
struct Packages;

impl usagi_runtime::ClassSource for Packages {
    type Class = String;

    fn layout(&self, _: &String) -> Option<std::sync::Arc<usagi_runtime::Layout>> {
        Some(std::sync::Arc::new(usagi_runtime::Layout::new(
            "Actor",
            vec![usagi_runtime::Property::new(
                "Health",
                1,
                0,
                usagi_runtime::Type::Int,
            )],
        )))
    }

    fn parent(&self, _: &String) -> Option<Option<String>> {
        Some(None)
    }

    fn apply(&self, _: &String, values: &mut usagi_runtime::Values) -> Option<()> {
        values.set(0, 0, usagi_runtime::Value::Int(100));
        Some(())
    }
}

impl usagi_runtime::ClassLibrary for Packages {
    fn find_class(&self, name: &str) -> Option<String> {
        name.eq_ignore_ascii_case("Actor")
            .then(|| "Engine.Actor".to_string())
    }

    fn find_type(&self, _: &String, _: &str) -> Option<usagi_runtime::Type> {
        None
    }

    fn find_function(&self, _: &String, _: &str) -> Option<String> {
        None
    }

    fn find_const(&self, _: &String, _: &str) -> Option<i64> {
        None
    }

    fn class_path(&self, class: &String) -> String {
        class.clone()
    }
}

#[test]
fn a_parent_in_the_packages() {
    let source = "class Mine extends Actor;\ndefaultproperties\n{\n    Health=100\n}";
    let p = project(&[source]);
    let class = p.classes().last().unwrap();
    let context = project_lint::Context::new(&p, &Packages);
    assert_eq!(context.project().len(), 1);
    let errors = project_lint::lint_in(&context, class, source);
    assert_eq!(errors.len(), 1);
    assert_eq!(
        errors[0].message,
        "`Health` is already `100` without this line, inherited from `Actor`"
    );
    // Without the text of the file, no fix is offered.
    let errors = project_lint::check_in(&context, class);
    assert!(errors[0].fix.is_none());
}

// R020 unused-function.

/// The names of the functions R020 reports in the class named `class`.
fn unused(sources: &[&str], class: &str) -> Vec<String> {
    let p = project(sources);
    let class = p.class(class).unwrap();
    let table = p.table(class);
    project_lint::check(&p, class)
        .into_iter()
        .filter(|e| e.lint == Some(Lint::UnusedFunction))
        .map(|e| {
            assert_eq!(e.severity, Lint::UnusedFunction.severity());
            assert!(e.fix.is_none());
            let (_, symbol) = table
                .iter()
                .find(|(_, s)| s.span.start == e.span.start)
                .expect("the span is a function's name");
            symbol.name.as_str().to_string()
        })
        .collect()
}

const USED: &str = "class Used extends Object;\n\
    delegate OnX();\n\
    function Lonely() {}\n\
    function Recursive(int N) { if (N > 0) Recursive(N - 1); }\n\
    function CalledHere() {}\n\
    function Caller() { CalledHere(); }\n\
    function ByMember() {}\n\
    function ByStatic() {}\n\
    function BySuper() {}\n\
    function ByChild() {}\n\
    function AssignedInCode() {}\n\
    function AssignedInDefaults() {}\n\
    function Setup() { OnX = AssignedInCode; }\n\
    function ReplicatedOnly() {}\n\
    function IgnoredOnly() {}\n\
    function Bodyless();\n\
    private function Hidden() {}\n\
    event Fired() {}\n\
    exec function Console() {}\n\
    native function Nat();\n\
    latent function Wait();\n\
    static final operator(16) int * (int A, Object B) { return A; }\n\
    replication { reliable if (Role == ROLE_Authority) ReplicatedOnly; }\n\
    state S\n\
    {\n\
    \x20   ignores IgnoredOnly;\n\
    \x20   function Lonely() {}\n\
    \x20   function OnlyInState() {}\n\
    \x20   function CalledInState() {}\n\
    Begin:\n\
    \x20   CalledInState();\n\
    }\n\
    defaultproperties\n\
    {\n\
    \x20   OnX=AssignedInDefaults\n\
    }\n";

const USER: &str = "class User extends Object;\n\
    var Used U;\n\
    function F() { U.ByMember(); class'Used'.static.ByStatic(); U.Caller(); U.Setup(); }\n\
    function G() { F(); }\n";

const CHILD: &str = "class UsedChild extends Used;\n\
    function Lonely() { Super.Lonely(); }\n\
    function H() { Super.BySuper(); ByChild(); H(); }\n";

#[test]
fn functions_nothing_uses() {
    assert_eq!(
        unused(&[OBJECT, USED, USER, CHILD], "Used"),
        [
            "Lonely",
            "Recursive",
            "ReplicatedOnly",
            "IgnoredOnly",
            "Bodyless",
            "OnlyInState"
        ]
    );
    // `G` is never called; `F` is, by `G`. An override isn't reported, and a
    // function that only calls itself is.
    assert_eq!(unused(&[OBJECT, USED, USER, CHILD], "User"), ["G"]);
    assert_eq!(unused(&[OBJECT, USED, USER, CHILD], "UsedChild"), ["H"]);
    // Without the classes that use them, they're unused.
    assert_eq!(
        unused(&[OBJECT, USED], "Used"),
        [
            "Lonely",
            "Recursive",
            "Caller",
            "ByMember",
            "ByStatic",
            "BySuper",
            "ByChild",
            "Setup",
            "ReplicatedOnly",
            "IgnoredOnly",
            "Bodyless",
            "OnlyInState"
        ]
    );
}

#[test]
fn unused_functions_need_the_whole_chain_and_script() {
    // The parent isn't in the project: `F` may override one of its events.
    let orphan = "class Orphan extends Missing;\nfunction F() {}\n";
    assert!(unused(&[OBJECT, orphan], "Orphan").is_empty());
    // Native code may call a native class's functions by name.
    let native = "class Nat extends Object native;\nfunction F() {}\n";
    assert!(unused(&[OBJECT, native], "Nat").is_empty());
    // A state's function may override an event the class inherits.
    let state = "class St extends Object;\nevent Tick() {}\nstate S { function Tick() {} }\n";
    assert!(unused(&[OBJECT, state], "St").is_empty());
}

#[test]
fn unused_function_message_and_suppression() {
    let source =
        "class Q extends Object;\nfunction F() {}\n// usagi: ignore[R020]\nfunction G() {}\n";
    let p = project(&[OBJECT, source]);
    let class = p.class("Q").unwrap();
    let errors = project_lint::lint(&p, class, source);
    let errors: Vec<_> = errors
        .iter()
        .filter(|e| e.lint == Some(Lint::UnusedFunction))
        .collect();
    assert_eq!(errors.len(), 1);
    assert_eq!(
        errors[0].message,
        "`F` is never used: nothing in the project calls it or refers to it"
    );
    assert_eq!(errors[0].span.line, Some(2));
}

/// Two classes with functions of the same names, which the uses in `code`
/// (the body of a function of a third class) may tell apart. The functions
/// of each that R020 reports, as `Class.Function`.
fn unused_of_two(code: &str) -> Vec<String> {
    let gun = "class Gun extends Object;\n\
        struct SAim { var int Pitch; };\n\
        var int Ammo;\n\
        var SAim Aim;\n\
        function Fire() {}\n\
        static function Make() {}\n\
        function Handler() {}\n\
        state Firing { function Fire() {} }\n";
    let bow = "class Bow extends Object;\n\
        function Fire() {}\n\
        static function Make() {}\n\
        function Handler() {}\n\
        function Ammo() {}\n\
        function Pitch() {}\n\
        function Unknown() {}\n";
    let user = format!(
        "class User extends Object;\n\
        var Gun G;\n\
        var class<Gun> GC;\n\
        var array<Object> Things;\n\
        delegate OnX();\n\
        function Use() {{ {} }}\n",
        code
    );
    let sources = [OBJECT, gun, bow, user.as_str()];
    ["Gun", "Bow"]
        .iter()
        .flat_map(|class| {
            unused(&sources, class)
                .into_iter()
                .map(move |f| format!("{}.{}", class, f))
        })
        .filter(|f| f != "Bow.Unknown")
        .collect()
}

#[test]
fn uses_are_looked_up_by_the_type_they_are_on() {
    let none = || {
        vec![
            "Gun.Fire",
            "Gun.Make",
            "Gun.Handler",
            "Bow.Fire",
            "Bow.Make",
            "Bow.Handler",
            "Bow.Ammo",
            "Bow.Pitch",
        ]
    };
    let without = |used: &[&str]| -> Vec<String> {
        none()
            .into_iter()
            .filter(|f| !used.contains(f))
            .map(String::from)
            .collect()
    };
    assert_eq!(unused_of_two(""), without(&[]));
    // A call on an object of a known class is that class's function.
    assert_eq!(unused_of_two("G.Fire();"), without(&["Gun.Fire"]));
    assert_eq!(unused_of_two("Gun(G).Fire();"), without(&["Gun.Fire"]));
    assert_eq!(
        unused_of_two("class'Gun'.static.Make();"),
        without(&["Gun.Make"])
    );
    assert_eq!(unused_of_two("GC.static.Make();"), without(&["Gun.Make"]));
    assert_eq!(unused_of_two("G.static.Make();"), without(&["Gun.Make"]));
    // A function as a value, assigned to a delegate.
    assert_eq!(unused_of_two("OnX = G.Handler;"), without(&["Gun.Handler"]));
    // A variable of the same name isn't the function, nor is a default value.
    assert_eq!(unused_of_two("G.Ammo = 1;"), without(&[]));
    assert_eq!(unused_of_two("G.default.Ammo = 1;"), without(&[]));
    // What it's on has no known class: any function of the name may be it.
    assert_eq!(
        unused_of_two("Things[0].Fire();"),
        without(&["Gun.Fire", "Bow.Fire"])
    );
    assert_eq!(unused_of_two("G.Aim.Pitch = 1;"), without(&["Bow.Pitch"]));
    assert_eq!(
        unused_of_two("Things[0].static.Make();"),
        without(&["Gun.Make", "Bow.Make"])
    );
    assert_eq!(
        unused_of_two("Mystery.static.Make();"),
        without(&["Gun.Make", "Bow.Make"])
    );
    // A function the class doesn't have, so its name is all that's known.
    assert_eq!(unused_of_two("G.Unknown();"), without(&[]));
    assert_eq!(
        unused(
            &[
                OBJECT,
                "class Bow extends Object;\nfunction Unknown() {}\n",
                "class Gun extends Object;\nvar Gun G;\nfunction F() { G.Unknown(); }\nfunction H() { F(); H(); }\n"
            ],
            "Bow"
        ),
        Vec::<String>::new()
    );
}

#[test]
fn inherited_names_and_super_are_looked_up_in_the_parents() {
    let base = "class Base extends Object;\n\
        var int Count;\n\
        function Fire() {}\n\
        function Reload() {}\n\
        state Firing { function Shoot() {} }\n";
    let other = "class Other extends Object;\n\
        function Fire() {}\n\
        function Reload() {}\n\
        function Count() {}\n\
        function Shoot() {}\n";
    let child = "class Child extends Base;\n\
        function F() { Fire(); Count = 1; }\n\
        function G() { Super(Base).Reload(); F(); G(); }\n\
        state Firing { function H() { Shoot(); H(); } Begin: G(); H(); }\n";
    let sources = [OBJECT, base, other, child];
    assert_eq!(unused(&sources, "Base"), Vec::<String>::new());
    assert_eq!(
        unused(&sources, "Other"),
        ["Fire", "Reload", "Count", "Shoot"]
    );
    // `Super` in a class whose parent isn't in the project: it may be any
    // `Fire`.
    let orphan = "class Orphan extends Missing;\nfunction F() { Super.Fire(); }\n";
    assert_eq!(
        unused(&[OBJECT, other, orphan], "Other"),
        ["Reload", "Count", "Shoot"]
    );
}

#[test]
fn delegates_assigned_in_default_properties() {
    let other = "class Other extends Object;\n\
        function OnPlain() {}\n\
        function OnQualified() {}\n\
        function OnSubobject() {}\n\
        function OnMissing() {}\n";
    let page = "class Page extends Object;\n\
        delegate OnX();\n\
        function OnPlain() {}\n\
        function OnQualified() {}\n\
        defaultproperties\n\
        {\n\
        \x20   Begin Object Class=Object Name=Button\n\
        \x20       OnX=OnPlain\n\
        \x20       OnX=Page.OnQualified\n\
        \x20       OnX=Button.OnSubobject\n\
        \x20       OnX=Other.Nothing\n\
        \x20   End Object\n\
        }\n";
    let sources = [OBJECT, other, page];
    assert_eq!(unused(&sources, "Page"), Vec::<String>::new());
    // A subobject's function may be any of the name.
    assert_eq!(
        unused(&sources, "Other"),
        ["OnPlain", "OnQualified", "OnMissing"]
    );
}

#[test]
fn state_functions_override_their_parent_states() {
    let parent = "class P extends Object;\n\
        function Tick() {}\n\
        state S { function Enter() {} Begin: Enter(); }\n";
    let child = "class C extends P;\n\
        state S { function Enter() {} function Own() {} }\n\
        state A { function Shared() {} Begin: Shared(); }\n\
        state B extends A { function Shared() {} function Tick() {} }\n";
    // `C`'s `S.Enter` overrides `P`'s, `B.Shared` overrides `A.Shared`, and
    // `B.Tick` the class's: only `S.Own` is its own, and nothing calls it.
    assert_eq!(unused(&[OBJECT, parent, child], "C"), ["Own"]);
    assert_eq!(unused(&[OBJECT, parent, child], "P"), ["Tick"]);
    // A class whose parent isn't in the project still uses what it calls.
    let orphan = "class Orphan extends Missing;\n\
        var P Other;\n\
        state S { function F() {} Begin: F(); Other.Tick(); }\n";
    assert_eq!(unused(&[OBJECT, parent, orphan], "P"), Vec::<String>::new());
}

/// The last source with R020's fixes applied, and the functions reported
/// without a fix.
fn remove_unused(sources: &[&str]) -> (String, Vec<String>) {
    let p = project(sources);
    let last = sources.last().unwrap();
    let class = p.classes().last().unwrap();
    let errors: Vec<_> = project_lint::lint(&p, class, last)
        .into_iter()
        .filter(|e| e.lint == Some(Lint::UnusedFunction))
        .collect();
    let fixes: Vec<_> = errors.iter().filter_map(|e| e.fix.clone()).collect();
    for fix in &fixes {
        assert_eq!(fix.applicability, Applicability::Unsafe);
        assert!(fix.title.starts_with("Remove the function `"));
    }
    let unfixed = errors
        .iter()
        .filter(|e| e.fix.is_none())
        .map(|e| last[e.span.start..e.span.end].to_string())
        .collect();
    (usagi_core::fix::apply(last, &fixes).0, unfixed)
}

#[test]
fn removing_unused_functions() {
    let source = "class Q extends Object;\n\
        \n\
        function Used() {}\n\
        \n\
        \x20 \t\n\
        function F()\n\
        {\n\
        \x20   Used();\n\
        }\n\
        \n\
        // About G\n\
        \n\
        \x20 simulated function G(); // A stub.\n\
        var int X; function H() {}\n\
        defaultproperties\n\
        {\n\
        }\n";
    let fixed = "class Q extends Object;\n\
        \n\
        function Used() {}\n\
        \n\
        // About G\n\
        var int X; \n\
        defaultproperties\n\
        {\n\
        }\n";
    assert_eq!(
        remove_unused(&[OBJECT, source]),
        (fixed.to_string(), vec![])
    );
    // Line endings are kept.
    let crlf = |s: &str| s.replace('\n', "\r\n");
    assert_eq!(
        remove_unused(&[OBJECT, &crlf(source)]),
        (crlf(fixed), vec![])
    );
    // The last line, with no line ending.
    assert_eq!(
        remove_unused(&[OBJECT, "class Q extends Object;\n\nfunction F() {}"]),
        ("class Q extends Object;\n".to_string(), vec![])
    );
}

#[test]
fn unused_functions_that_code_needs_to_compile_have_no_fix() {
    // Named in the replication block, or in a state's `ignores`.
    let net = "class N extends Object;\n\
        var int V;\n\
        replication { reliable if (Role == ROLE_Authority) Rep, V; }\n\
        function Rep() {}\n\
        function Ignored() {}\n\
        function Gone() {}\n";
    // (An `ignores` of a function nobody declares doesn't compile anyway.)
    let child = "class C extends N;\nstate S { ignores Ignored, Nothing; }\n";
    let (fixed, unfixed) = remove_unused(&[OBJECT, child, net]);
    assert_eq!(unfixed, ["Rep", "Ignored"]);
    assert!(!fixed.contains("Gone"));
    // A class whose parent isn't in the project may ignore any of the name.
    let orphan = "class O extends Missing;\nstate S { ignores Gone; }\n";
    assert_eq!(
        remove_unused(&[OBJECT, child, orphan, net]).1,
        ["Rep", "Ignored", "Gone"]
    );
    // Another function of its family may call it as `Super.Hook()`.
    let base = "class B extends Object;\nfunction Hook() {}\n";
    let derived = "class D extends B;\nfunction Hook() { Super.Hook(); }\n";
    assert_eq!(remove_unused(&[OBJECT, derived, base]).1, ["Hook"]);
    // Without the source, there's no fix.
    let p = project(&[OBJECT, base]);
    let class = p.class("B").unwrap();
    assert!(
        project_lint::check(&p, class)
            .iter()
            .all(|e| e.fix.is_none())
    );
}

#[test]
fn a_state_function_that_overrides_nothing_says_so() {
    // As if meant to override the weapon's function, in the pawn's state.
    let weapon = "class Weapon extends Object;\nfunction bool AllowSprint() { return true; }\n";
    let pawn = "class Pawn extends Object;\n\
        var Weapon W;\n\
        function bool CanSprint() { return W.AllowSprint(); }\n\
        state Mantling { function bool AllowSprint(); }\n\
        function Tick() { CanSprint(); Tick(); }\n";
    let p = project(&[OBJECT, weapon, pawn]);
    let class = p.class("Pawn").unwrap();
    let messages: Vec<_> = project_lint::check(&p, class)
        .into_iter()
        .filter(|e| e.lint == Some(Lint::UnusedFunction))
        .map(|e| e.message)
        .collect();
    assert_eq!(
        messages,
        [
            "`AllowSprint` is never used: it's declared in state `Mantling`, but `Pawn` has no \
             function of that name for it to override, and nothing calls it",
            "`Tick` is never used: nothing in the project calls it or refers to it",
        ]
    );
}

// R021 unused-variable and R022 variable-set-but-never-read.

/// The `(code, name)` of each R021 and R022 problem in the class named
/// `class`, in order.
fn unread(sources: &[&str], class: &str) -> Vec<(&'static str, String)> {
    let p = project(sources);
    let class = p.class(class).unwrap();
    let table = p.table(class);
    project_lint::check(&p, class)
        .into_iter()
        .filter(|e| {
            matches!(
                e.lint,
                Some(Lint::UnusedVariable | Lint::VariableSetButNeverRead)
            )
        })
        .map(|e| {
            let lint = e.lint.unwrap();
            assert_eq!(e.severity, lint.severity());
            assert!(e.fix.is_none());
            let (_, symbol) = table
                .iter()
                .find(|(_, s)| s.span.start == e.span.start)
                .expect("the span is a variable's name");
            (lint.code(), symbol.name.as_str().to_string())
        })
        .collect()
}

const VARS: &str = "class Vars extends Object;\n\
    var int Unused;\n\
    var int A, B;\n\
    var int OnlyDefault;\n\
    var int OnlyWritten;\n\
    var int Both;\n\
    var int Read;\n\
    var int ReadByMember;\n\
    var int ReadByDefault;\n\
    var int ReadByChild;\n\
    var int WrittenByMember;\n\
    var int ReadUnknown;\n\
    var int ReadInState;\n\
    var int Replicated;\n\
    var int InSubobject;\n\
    var int SetByChild;\n\
    var() int Edited;\n\
    var private int Hidden;\n\
    var native int Nat;\n\
    var config int Conf;\n\
    var globalconfig int Global;\n\
    var localized string Loc;\n\
    var input float Axis;\n\
    var automated int Auto;\n\
    var deprecated int Old;\n\
    function F() { local int L; L = Read + B; OnlyWritten = 2; Both = 1; L = Default.A; }\n\
    replication { reliable if (Role == ROLE_Authority) Replicated; }\n\
    state S { Begin: ReadInState++; Sleep(ReadInState); }\n\
    defaultproperties\n\
    {\n\
    \x20   OnlyDefault=1\n\
    \x20   Both=2\n\
    \x20   Begin Object Class=Foo Name=Sub\n\
    \x20       InSubobject=1\n\
    \x20   End Object\n\
    }\n";

const VARS_USER: &str = "class VarUser extends Vars;\n\
    var Vars Other;\n\
    var int OwnUnused;\n\
    function G(Vars V, Object O) {\n\
    \x20   local int L;\n\
    \x20   L = V.ReadByMember;\n\
    \x20   L = class'Vars'.default.ReadByDefault;\n\
    \x20   L = ReadByChild;\n\
    \x20   Other.WrittenByMember = 1;\n\
    \x20   L = O.ReadUnknown;\n\
    }\n\
    defaultproperties\n\
    {\n\
    \x20   SetByChild=3\n\
    }\n";

#[test]
fn variables_nothing_reads() {
    let vars = [OBJECT, VARS, VARS_USER];
    let expected = |list: &[(&'static str, &str)]| {
        list.iter()
            .map(|&(code, name)| (code, name.to_string()))
            .collect::<Vec<_>>()
    };
    // Not reported: variables read in code (`B`, `Read`, `Default.A`, state
    // code), through another object (`ReadByMember`, `ReadByDefault`,
    // `ReadByChild`) or through one whose type isn't known (`ReadUnknown`),
    // and those that native code, the `.ini` and `.int` files, input, the
    // engine's components or old packages may use, and private ones (R011).
    assert_eq!(
        unread(&vars, "Vars"),
        expected(&[
            ("R021", "Unused"),
            ("R022", "OnlyDefault"),
            ("R022", "OnlyWritten"),
            ("R022", "Both"),
            ("R022", "WrittenByMember"),
            // Being replicated isn't a use.
            ("R021", "Replicated"),
            // A subobject's block sets its class's variables, by name.
            ("R022", "InSubobject"),
            // A child's `defaultproperties` sets the parent's variable.
            ("R022", "SetByChild"),
            // `var()` isn't exempt.
            ("R021", "Edited"),
        ])
    );
    assert_eq!(unread(&vars, "VarUser"), expected(&[("R021", "OwnUnused")]));
    // Without the class that reads them, they're unused.
    assert_eq!(
        unread(&[OBJECT, VARS], "Vars")
            .into_iter()
            .map(|(_, name)| name)
            .collect::<Vec<_>>(),
        [
            "Unused",
            "OnlyDefault",
            "OnlyWritten",
            "Both",
            "ReadByMember",
            "ReadByDefault",
            "ReadByChild",
            "WrittenByMember",
            "ReadUnknown",
            "Replicated",
            "InSubobject",
            "SetByChild",
            "Edited"
        ]
    );
}

#[test]
fn unread_variables_say_what_sets_them() {
    let p = project(&[OBJECT, VARS]);
    let class = p.class("Vars").unwrap();
    let messages: Vec<String> = project_lint::check(&p, class)
        .into_iter()
        .map(|e| e.message)
        .collect();
    for expected in [
        "`Unused` is never used: nothing in the project reads or sets it",
        "`OnlyWritten` is set but never read: it's only assigned in code, and nothing reads it",
        "`OnlyDefault` is set but never read: it's only set in `defaultproperties`, and nothing reads it",
        "`Both` is set but never read: it's assigned in code and set in `defaultproperties`, and nothing reads it",
    ] {
        assert!(messages.iter().any(|m| m == expected), "{expected}");
    }
}

#[test]
fn variables_of_incomplete_and_native_classes_are_kept() {
    // The parent isn't in the project: the class's variables may be read by
    // code there.
    assert_eq!(
        unread(
            &[OBJECT, "class Orphan extends Missing;\nvar int X;\n"],
            "Orphan"
        ),
        []
    );
    // Native code may read a native class's variables.
    assert_eq!(
        unread(
            &[OBJECT, "class Nat extends Object native;\nvar int X;\n"],
            "Nat"
        ),
        []
    );
    // A suppression comment works as it does for the others.
    let source = "class Q extends Object;\n// usagi: ignore[R021]\nvar int X;\nvar int Y;\n";
    let p = project(&[OBJECT, source]);
    let class = p.class("Q").unwrap();
    let errors = project_lint::lint(&p, class, source);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].message.contains("`Y`"));
}

/// The names C022 reports in the last source, with the others in the
/// project.
fn undeclared_names(sources: &[&str]) -> Vec<String> {
    let p = project(sources);
    let last = sources.last().unwrap();
    let class = p.classes().last().unwrap();
    project_lint::lint(&p, class, last)
        .into_iter()
        .filter(|e| e.lint == Some(Lint::UndeclaredName))
        .map(|e| {
            assert!(e.fix.is_none());
            last[e.span.start..e.span.end].to_string()
        })
        .collect()
}

#[test]
fn names_nothing_declares() {
    let pawn = "class Pawn extends Actor;\n\
        var int Own;\n\
        function F(int Arg)\n\
        {\n\
        \x20   local int L;\n\
        \x20   A = B;\n\
        \x20   Own = Health + Flags + Arg + L + LIMIT;\n\
        }\n";
    assert_eq!(undeclared_names(&[OBJECT, ACTOR, pawn]), ["A", "B"]);
    // Not while part of the chain isn't in the project.
    assert_eq!(undeclared_names(&[ACTOR, pawn]), Vec::<String>::new());
}

#[test]
fn names_declared_elsewhere_or_known_to_the_compiler() {
    let gun = "class Gun extends Object;\n\
        enum EMode { MODE_Fire };\n\
        struct Shot { var int Damage; };\n";
    let owner = "class Owner extends Object;\nvar int Ammo;\n";
    let helper = "class Helper extends Object within Owner;\n";
    let pawn = "class Pawn extends Helper;\n\
        var EMode Mode;\n\
        function F()\n\
        {\n\
        \x20   const LOCAL_LIMIT = 2;\n\
        }\n\
        function G(int N)\n\
        {\n\
        \x20   // Another class's enum value, an enum, a class, a compiler word,\n\
        \x20   // a const another function declares, and the `within` class's.\n\
        \x20   Mode = MODE_Fire;\n\
        \x20   N = EMode.EnumCount + Gun.Default.X + ArrayCount(Self.Ammo) + LOCAL_LIMIT;\n\
        \x20   Ammo = N;\n\
        \x20   // A call may be a cast to a class no source declares.\n\
        \x20   Viewport(N);\n\
        }\n";
    assert_eq!(
        undeclared_names(&[OBJECT, gun, owner, helper, pawn]),
        Vec::<String>::new()
    );
    // A `within` class that isn't in the project may have anything.
    let lost = "class Lost extends Object within Gone;\nfunction F() { X = 1; }\n";
    assert_eq!(undeclared_names(&[OBJECT, lost]), Vec::<String>::new());
    // With no `within`, the name is reported.
    let plain = "class Plain extends Object;\nfunction F() { X = 1; }\n";
    assert_eq!(undeclared_names(&[OBJECT, plain]), ["X"]);
}

#[test]
fn calls_are_checked_with_the_compiled_classes() {
    let pawn = "class Pawn extends Actor;\n\
        delegate OnHit();\n\
        function F(int N)\n\
        {\n\
        \x20   F(1);\n\
        \x20   OnHit();\n\
        \x20   Viewport(N);\n\
        \x20   Missing(N);\n\
        }\n";
    let p = project(&[OBJECT, ACTOR, pawn]);
    let class = p.classes().last().unwrap();
    let names = |context: &project_lint::Context| -> Vec<String> {
        project_lint::lint_in(context, class, pawn)
            .into_iter()
            .filter(|e| e.lint == Some(Lint::UndeclaredName))
            .map(|e| pawn[e.span.start..e.span.end].to_string())
            .collect()
    };
    // Without them, a call may be a cast to a class only they declare.
    let library = usagi_runtime::NoLibrary;
    assert_eq!(
        names(&project_lint::Context::new(&p, &library)),
        Vec::<String>::new()
    );
    let compiled = |name: &str| name.eq_ignore_ascii_case("Viewport");
    let context = project_lint::Context::new(&p, &library).with_compiled(&compiled);
    assert_eq!(names(&context), ["Missing"]);
}

#[test]
fn only_the_selected_lints_run() {
    let pawn = "class Pawn extends Actor;\nfunction F() { A = 1; }\n";
    let p = project(&[OBJECT, ACTOR, pawn]);
    let class = p.classes().last().unwrap();
    let library = usagi_runtime::NoLibrary;
    let context = project_lint::Context::new(&p, &library);
    let run = |enabled: &dyn Fn(Lint) -> bool| {
        project_lint::lint_selected(&context, class, pawn, enabled)
            .into_iter()
            .map(|e| e.lint)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        run(&|_| true),
        [
            Some(Lint::UndeclaredName),
            Some(Lint::CouldBeStatic),
            Some(Lint::UnusedFunction)
        ]
    );
    assert_eq!(
        run(&|lint| lint == Lint::UnusedFunction),
        [Some(Lint::UnusedFunction)]
    );
    assert_eq!(run(&|_| false), []);
}

#[test]
fn calls_and_the_names_of_their_functions_arguments() {
    let pawn = "class Pawn extends Actor;\n\
        function Hit(int Damage, optional bool bFatal) {}\n\
        function F(Pawn Other, int Damage)\n\
        {\n\
        \x20   Hit(Damage, true);\n\
        \x20   Other.Hit(3,);\n\
        \x20   Missing(1);\n\
        \x20   new class'Pawn';\n\
        }\n";
    let p = project(&[OBJECT, ACTOR, pawn]);
    let class = p.classes().last().unwrap();
    let table = p.table(class);
    let calls = table.calls();
    assert_eq!(calls.len(), 3);
    let names = |i: usize| {
        let function = project_lint::called_function(&p, class, calls[i].scope, &calls[i].callee);
        function.map(|f| project_lint::argument_names(&p, f))
    };
    assert_eq!(names(0), Some(vec!["Damage", "bFatal"]));
    assert_eq!(names(1), Some(vec!["Damage", "bFatal"]));
    assert_eq!(names(2), None);
    // Each argument's text, and its name if it's a bare name.
    let arguments = |i: usize| {
        (calls[i].arguments.iter())
            .map(|a| {
                a.as_ref().map(|(span, name)| {
                    (
                        &pawn[span.start..span.end],
                        name.as_ref().map(|n| n.as_str().to_string()),
                    )
                })
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        arguments(0),
        [
            Some(("Damage", Some("Damage".to_string()))),
            Some(("true", None))
        ]
    );
    assert_eq!(arguments(1), [Some(("3", None)), None]);
}

#[test]
fn calls_with_missing_or_too_many_arguments() {
    let base = "class Base extends Object;\n\
        function None0() {}\n\
        function Two(int A, float B) {}\n\
        function Opt(int A, optional int B, optional int C) {}\n\
        function Skipper(optional int A, int B) {}\n\
        static function Make(coerce string S) {}\n\
        delegate OnHit(int Damage);\n\
        function Bodyless(int A);\n\
        function Base(int A, int B) {}\n\
        static final operator(16) float Dot(float A, float B);\n";
    let source = "class T extends Base;\n\
        function F(T Other)\n\
        {\n\
        \x20   None0();\n\
        \x20   None0(1);\n\
        \x20   Two(1, 2.0);\n\
        \x20   Two(1);\n\
        \x20   Two();\n\
        \x20   Two(1,);\n\
        \x20   Two(, 2.0);\n\
        \x20   Two(1, 2.0, 3);\n\
        \x20   Opt(1);\n\
        \x20   Opt(1,,3);\n\
        \x20   Opt(1, 2, 3, 4);\n\
        \x20   Opt();\n\
        \x20   Skipper(,2);\n\
        \x20   Skipper(1);\n\
        \x20   Other.Two(1);\n\
        \x20   global.Two(1);\n\
        \x20   OnHit();\n\
        \x20   Bodyless();\n\
        \x20   Make(\"a\");\n\
        \x20   Unknown(1, 2);\n\
        \x20   Pawn(Other);\n\
        \x20   Two(Two(1), 2);\n\
        \x20   Base(Other);\n\
        \x20   Base();\n\
        \x20   Two(1, 2.0,);\n\
        \x20   Dot(1.0);\n\
        }\n";
    let sources = [OBJECT, base, source];
    assert_eq!(
        problems_of(Lint::MissingArgument, &sources),
        found(&[
            (7, "Two(1)"),
            (8, "Two()"),
            (9, "Two(1,)"),
            (10, "Two(, 2.0)"),
            (15, "Opt()"),
            (17, "Skipper(1)"),
            (18, "Other.Two(1)"),
            (19, "global.Two(1)"),
            (20, "OnHit()"),
            (21, "Bodyless()"),
            (25, "Two(1)"),
            (27, "Base()"),
        ])
    );
    assert_eq!(
        problems_of(Lint::TooManyArguments, &sources),
        found(&[(5, "1"), (11, "3"), (14, "4"), (28, "Two(1, 2.0,)")])
    );
    // Messages name what's missing.
    let p = project(&sources);
    let class = p.classes().last().unwrap();
    let errors: Vec<_> = project_lint::lint(&p, class, source)
        .into_iter()
        .filter(|e| e.lint == Some(Lint::MissingArgument))
        .collect();
    assert_eq!(
        errors[0].message,
        "call of `Two` leaves out the argument `B`"
    );
    assert_eq!(
        errors[1].message,
        "call of `Two` leaves out the arguments `A`, `B`"
    );
    // They're errors, selected by default, that need the project.
    for lint in [Lint::MissingArgument, Lint::TooManyArguments] {
        assert!(lint.needs_project() && !lint.is_opt_in());
    }
}

/// An `Object` with the operators, structs and enum the type checks need.
const TYPED_OBJECT: &str = "class Object;\n\
    var Object Outer;\n\
    const SEVEN = 7;\n\
    struct Vector { var float X, Y, Z; };\n\
    struct Plane extends Vector { var float W; };\n\
    enum EColor { C_Red, C_Blue };\n\
    native(146) static final operator(16) int + ( int A, int B );\n\
    native(174) static final operator(20) float + ( float A, float B );\n\
    native(112) static final operator(40) string $ ( coerce string A, coerce string B );\n\
    native(143) static final preoperator int - ( int A );\n\
    native(169) static final preoperator float - ( float A );\n\
    native static final operator(34) byte += ( out byte A, byte B );\n\
    native static final operator(34) int += ( out int A, int B );\n\
    native static final operator(34) float += ( out float A, float B );\n\
    native static final function Log( coerce string S );\n";
const TYPED_ACTOR: &str = "class Actor extends Object;\n\
    native final function Actor Spawn( class<Actor> SpawnClass );\n\
    native final iterator function AllActors( class<Actor> BaseClass, out Actor A );\n\
    function TakeName( name N );\n\
    function TakeOut( out int I );\n\
    function TakePawn( Pawn P );\n\
    function TakeActor( Actor A );\n\
    function TakeByte( byte B );\n\
    function TakeMissing( Missing M );\n";
const TYPED_PAWN: &str = "class Pawn extends Actor;\n";

/// The messages of `lint`'s problems in `class`.
fn messages(p: &Project, class: ClassId, lint: Lint) -> Vec<String> {
    (project_lint::check(p, class).into_iter())
        .filter(|e| e.lint == Some(lint))
        .map(|e| e.message)
        .collect()
}

/// `problems_of` for a class `T extends Actor` with `body` as its code,
/// after locals of every type the tests use.
fn typed_problems(lint: Lint, body: &str) -> Vec<(usize, String)> {
    let source = format!(
        "class T extends Actor;\n\
        function F()\n\
        {{\n\
        \x20   local string S; local name N; local bool B; local byte Bt; local int I;\n\
        \x20   local float Fl; local Pawn P; local Actor A; local Object O;\n\
        \x20   local class<Pawn> PC; local EColor C; local Vector V; local Plane Pl;\n\
        {body}\
        }}\n"
    );
    problems_of(lint, &[TYPED_OBJECT, TYPED_ACTOR, TYPED_PAWN, &source])
}

/// Each line of `lines`, after the six lines `typed_problems` puts first.
fn on_lines<'a>(found_on: &[(usize, &'a str)]) -> Vec<(usize, String)> {
    found(
        &found_on
            .iter()
            .map(|&(l, t)| (l + 6, t))
            .collect::<Vec<_>>(),
    )
}

#[test]
fn an_assignment_of_a_type_that_doesnt_fit() {
    let body = "    N = S;\n\
        \x20   B = 1;\n\
        \x20   P = A;\n\
        \x20   A = P;\n\
        \x20   P = None;\n\
        \x20   PC = class'Actor';\n\
        \x20   PC = class'Pawn';\n\
        \x20   C = 1;\n\
        \x20   C = C;\n\
        \x20   V = Pl;\n\
        \x20   Pl = V;\n\
        \x20   Fl = I;\n\
        \x20   S = I $ Fl $ P $ V;\n\
        \x20   O = class'Pawn';\n\
        \x20   N = name(S);\n\
        \x20   N = Unknown;\n\
        \x20   P = Spawn(class'Pawn');\n\
        \x20   P = Spawn(class'Actor');\n\
        \x20   V = vect(1, 2, 3);\n\
        \x20   N = 'Name';\n\
        \x20   S = \"x\" + 1;\n\
        \x20   P = Pawn(A);\n\
        \x20   A = Texture'Pkg.Tex';\n\
        \x20   B = Pl == Pl;\n";
    assert_eq!(
        typed_problems(Lint::TypeMismatch, body),
        on_lines(&[
            (1, "S"),
            (2, "1"),
            (3, "A"),
            (6, "class'Actor'"),
            (8, "1"),
            (11, "V"),
            (18, "Spawn(class'Actor')"),
            // `S = "x" + 1`: no `+` takes a `string` and an `int`, so the
            // operator is reported, and the assignment has no type.
            (21, "\"x\" + 1"),
        ])
    );
    let p = project(&[
        TYPED_OBJECT,
        "class T extends Object;\nfunction F() { local name N; local string S; N = S; }\n",
    ]);
    let class = p.class("T").unwrap();
    let errors = messages(&p, class, Lint::TypeMismatch);
    assert_eq!(errors, ["a `string` can't be assigned to a `name`"]);
    assert!(Lint::TypeMismatch.needs_project() && !Lint::TypeMismatch.is_opt_in());
    assert!(Lint::ImplicitNarrowing.needs_project() && Lint::ImplicitNarrowing.is_opt_in());
}

/// Every operator, condition and index is checked wherever it is, not only
/// where a value is put: one nested in another, in a bare statement or in a
/// condition, and each problem is reported once, at the operator that has it.
#[test]
fn operators_with_no_overload_anywhere() {
    let object = TYPED_OBJECT.replace(
        "native static final function Log",
        "struct Rotator { var int Pitch, Yaw, Roll; };\n\
         native static final operator(34) Vector >> ( Vector A, Rotator B );\n\
         native static final function Log",
    );
    let source = "class T extends Object;\n\
        function F()\n\
        {\n\
        \x20   local Vector V; local Rotator R; local string S; local int I, Arr[4]; local bool B;\n\
        \x20   V = V >> R;\n\
        \x20   V = V + (V >> S);\n\
        \x20   V >> S;\n\
        \x20   if (V >> S) {}\n\
        \x20   S = -S;\n\
        \x20   I = Arr[S];\n\
        \x20   Arr[I + 1] = 2;\n\
        \x20   if (I) {}\n\
        \x20   if (B) {} else if (S) {}\n\
        \x20   while (S) {}\n\
        \x20   for (I = 0; I; I++) {}\n\
        \x20   do {} until (S);\n\
        \x20   B = (I + 1) > 2;\n\
        \x20   while (B) {}\n\
        }\n";
    let p = project(&[&object, source]);
    let class = p.class("T").unwrap();
    assert_eq!(
        messages(&p, class, Lint::TypeMismatch),
        [
            "an array index must be `int`, not `string`",
            "the condition of `if` must be `bool`, not `int`",
            "the condition of `else if` must be `bool`, not `string`",
            "the condition of `while` must be `bool`, not `string`",
            "the condition of `for` must be `bool`, not `int`",
            "the condition of `until` must be `bool`, not `string`",
            // Then the operators: the nested one, the bare one and the
            // one in a condition, each once, and the unary.
            "no `>>` takes a `Vector` and a `string`",
            "no `>>` takes a `Vector` and a `string`",
            "no `>>` takes a `Vector` and a `string`",
            "no `-` takes a `string`",
        ]
    );
    // Without the game's `Object`, there are no operators to check against.
    let p = project(&["class Object;\n", source]);
    let errors = messages(&p, p.class("T").unwrap(), Lint::TypeMismatch);
    assert!(errors.iter().all(|e| !e.starts_with("no `")), "{errors:?}");
}

/// The places UCC wants a type of: `assert`, a replication condition,
/// `new`'s parts, `Insert` and `Remove`, and `case` labels.
#[test]
fn places_that_want_a_type() {
    let object = TYPED_OBJECT.replace(
        "native static final function Log",
        "native static final operator(24) bool == ( int A, int B );\n\
         native static final function Log",
    );
    let class = "class Thing extends Object;\n";
    let source = "class T extends Object;\n\
        var int Count;\n\
        var array<int> Ints;\n\
        var array<string> Names;\n\
        replication\n\
        {\n\
        \x20   reliable if (Count) Count;\n\
        \x20   reliable if (Count == 1 && Ints.Length > 0) Names;\n\
        }\n\
        function F(Object O, class<Thing> TC, string Nm)\n\
        {\n\
        \x20   local int I; local string S; local bool B; local EColor C; local Thing Th;\n\
        \x20   assert(S);\n\
        \x20   assert(B);\n\
        \x20   O = new(O, S, 0) class'Thing';\n\
        \x20   O = new(S, S, S) TC;\n\
        \x20   O = new(None, Nm, I) O;\n\
        \x20   Ints.Insert(S, 1);\n\
        \x20   Ints.Remove(0, Th);\n\
        \x20   Ints.Insert(I, 1);\n\
        \x20   Th.Remove(S, S);\n\
        \x20   switch (C)\n\
        \x20   {\n\
        \x20       case C_Red: break;\n\
        \x20       case 1: break;\n\
        \x20       case S: break;\n\
        \x20       case \"x\": break;\n\
        \x20   }\n\
        \x20   switch (S)\n\
        \x20   {\n\
        \x20       case \"a\": break;\n\
        \x20       case I: break;\n\
        \x20   }\n\
        }\n\
        function Remove(string A, string B) {}\n";
    let p = project(&[&object, class, source]);
    let class = p.class("T").unwrap();
    assert_eq!(
        messages(&p, class, Lint::TypeMismatch),
        [
            "the condition of `replication` must be `bool`, not `int`",
            "the condition of `assert` must be `bool`, not `string`",
            "the outer object of `new` must be `Object`, not `string`",
            "the flags of `new` must be `int`, not `string`",
            "the class of `new` must be `class<Object>`, not `Object`",
            // `Insert` and `Remove` of a dynamic array, not of a `Thing`.
            "an argument of `Insert` must be `int`, not `string`",
            "an argument of `Remove` must be `int`, not `Thing`",
            // A `case` label is of the subject's type, and an enum takes
            // only its own values.
            "a `case` label must be `EColor`, not `int`",
            "a `case` label must be `EColor`, not `string`",
            "a `case` label must be `EColor`, not `string`",
            "a `case` label must be `string`, not `int`",
        ],
    );
}

#[test]
fn a_conversion_that_may_lose_part_of_the_value() {
    let body = "    Bt = I;\n\
        \x20   Bt = 5;\n\
        \x20   Bt = 300;\n\
        \x20   I = Fl;\n\
        \x20   I = 2.0;\n\
        \x20   I = 2.5;\n\
        \x20   Bt = byte(I);\n\
        \x20   Bt = I + 1;\n\
        \x20   Bt += 1;\n\
        \x20   I = -3;\n\
        \x20   Bt = -3;\n\
        \x20   Fl = I;\n\
        \x20   I = Bt;\n\
        \x20   Bt += I;\n\
        \x20   I += Fl;\n\
        \x20   Fl += I;\n\
        \x20   I += 2;\n\
        \x20   S += 1;\n";
    assert_eq!(
        typed_problems(Lint::ImplicitNarrowing, body),
        on_lines(&[
            (1, "I"),
            (3, "300"),
            (4, "Fl"),
            (6, "2.5"),
            (8, "I + 1"),
            (11, "-3"),
            (14, "I"),
            (15, "Fl"),
        ])
    );
    // A compound assignment no overload takes is a mismatch.
    assert_eq!(
        typed_problems(Lint::TypeMismatch, body),
        on_lines(&[(18, "1")])
    );
    let p = project(&[
        TYPED_OBJECT,
        "class T extends Object;\nfunction F() { local string S; S += 1; }\n",
    ]);
    assert_eq!(
        messages(&p, p.class("T").unwrap(), Lint::TypeMismatch),
        ["no `+=` takes a `string` and a `int`"]
    );
    let p = project(&[
        TYPED_OBJECT,
        "class T extends Object;\nfunction F() { local byte B; local float F; B = F; }\n",
    ]);
    let errors = messages(&p, p.class("T").unwrap(), Lint::ImplicitNarrowing);
    assert_eq!(
        errors[0],
        "`float` converted to `byte` without a cast, which may lose part of it: write `byte(...)` if it's meant"
    );
}

#[test]
fn a_return_of_a_type_that_doesnt_fit() {
    let source = "class T extends Object;\n\
        function name GetName() { local string S; return S; }\n\
        function float GetFloat() { return 1; }\n\
        function byte GetByte() { local int I; return I; }\n\
        function Object GetObject() { return None; }\n\
        function NoValue() { return; }\n\
        state Idle\n\
        {\n\
        Begin:\n\
        \x20   Sleep(1);\n\
        }\n";
    let sources = [TYPED_OBJECT, source];
    assert_eq!(
        problems_of(Lint::TypeMismatch, &sources),
        found(&[(2, "S")])
    );
    assert_eq!(
        problems_of(Lint::ImplicitNarrowing, &sources),
        found(&[(4, "I")])
    );
    let p = project(&sources);
    let errors = messages(&p, p.class("T").unwrap(), Lint::TypeMismatch);
    assert_eq!(errors, ["`GetName` returns a `name`, not a `string`"]);
}

#[test]
fn static_calls_lengths_and_array_counts_have_types() {
    let helper = "class H extends Object;\n\
        static function TakeName(name N) {}\n";
    let source = "class T extends Object;\n\
        var class<H> Kind;\n\
        var array<int> List;\n\
        var int Fixed[4];\n\
        function F()\n\
        {\n\
        \x20   class'H'.static.TakeName(\"a\");\n\
        \x20   Kind.static.TakeName(\"b\");\n\
        \x20   Kind.static.TakeName('ok');\n\
        \x20   if (List.Length + \"c\" > 0) {}\n\
        \x20   if (ArrayCount(Fixed) + \"d\" > 0) {}\n\
        \x20   if (List.Length + 1 > 0) {}\n\
        }\n";
    assert_eq!(
        problems_of(Lint::TypeMismatch, &[TYPED_OBJECT, helper, source]),
        found(&[
            (10, "List.Length + \"c\""),
            (11, "ArrayCount(Fixed) + \"d\""),
            (7, "\"a\""),
            (8, "\"b\"")
        ])
    );
}

#[test]
fn calls_through_super_are_checked() {
    let parent = "class P extends Object;\n\
        function TakeName(name N) {}\n";
    let child = "class C extends P;\n\
        function TakeName(name N)\n\
        {\n\
        \x20   Super.TakeName(\"x\");\n\
        \x20   Super(P).TakeName(\"y\");\n\
        \x20   Super.TakeName('ok');\n\
        \x20   Super(Missing).TakeName(\"z\");\n\
        }\n";
    assert_eq!(
        problems_of(Lint::TypeMismatch, &[TYPED_OBJECT, parent, child]),
        found(&[(4, "\"x\""), (5, "\"y\"")])
    );
}

#[test]
fn what_ucc_accepts_is_not_reported() {
    // Anything converts to a `coerce` parameter, assigned to as well.
    let source = "class T extends Object;\n\
        function F(coerce name N, name M) { N = \"x\"; M = \"x\"; }\n\
        function G(Object O) { switch (None) { case O: break; } }\n";
    assert_eq!(
        problems_of(Lint::TypeMismatch, &[TYPED_OBJECT, source]),
        found(&[(2, "\"x\"")])
    );
}

#[test]
fn an_argument_of_a_type_that_doesnt_fit() {
    let body = "    TakeName(\"x\");\n\
        \x20   TakeOut(Bt);\n\
        \x20   TakeOut(I);\n\
        \x20   TakeActor(P);\n\
        \x20   TakePawn(A);\n\
        \x20   TakeByte(I);\n\
        \x20   Log(P);\n\
        \x20   Log(V);\n\
        \x20   foreach AllActors(class'Pawn', P) {}\n\
        \x20   foreach AllActors(class'Actor', A) {}\n\
        \x20   foreach AllActors(PC, P) {}\n\
        \x20   TakeName();\n\
        \x20   Pawn(A);\n\
        \x20   TakeOut(5);\n\
        \x20   TakeOut(SEVEN);\n\
        \x20   TakeMissing(I);\n";
    assert_eq!(
        typed_problems(Lint::TypeMismatch, body),
        on_lines(&[
            (1, "\"x\""),
            (2, "Bt"),
            (5, "A"),
            (11, "P"),
            (14, "5"),
            (15, "SEVEN")
        ])
    );
    assert_eq!(
        typed_problems(Lint::ImplicitNarrowing, body),
        on_lines(&[(6, "I")])
    );
    let source = "class T extends Actor;\n\
        function F() { local byte B; TakeName(\"x\"); TakeOut(B); TakeOut(1); }\n";
    let p = project(&[TYPED_OBJECT, TYPED_ACTOR, TYPED_PAWN, source]);
    assert_eq!(
        messages(&p, p.class("T").unwrap(), Lint::TypeMismatch),
        [
            "argument `N` of `TakeName` is a `name`, not a `string`",
            "argument `I` of `TakeOut` is `out`, so must be a variable of type `int`, not a `byte`",
            "argument `I` of `TakeOut` is `out`, so must be a variable, not a value",
        ]
    );
}

#[test]
fn class_is_a_class_of_the_class_compiled() {
    let object = "class Object;\nvar native const class Class;\nvar Object Outer;\n";
    let pawn = "class Pawn extends Object;\n";
    let inner = "class Inner extends Object within Pawn;\n";
    let source = "class T extends Object;\n\
        function F()\n\
        {\n\
        \x20   local int I; local class<T> CT; local class<Pawn> CP; local class C; local T Other; local Pawn P; local Inner In;\n\
        \x20   I = self.Class;\n\
        \x20   I = Class;\n\
        \x20   CT = Class;\n\
        \x20   CT = Other.Class;\n\
        \x20   CP = Class;\n\
        \x20   C = CP;\n\
        \x20   I = C;\n\
        \x20   CP = Other.Class;\n\
        \x20   CT = default.Class;\n\
        \x20   CP = default.Class;\n\
        \x20   CP = P.Class;\n\
        \x20   CT = P.Class;\n\
        \x20   CP = P.default.Class;\n\
        \x20   P = In.Outer;\n\
        \x20   In = P.Outer;\n\
        }\n";
    let sources = [object, pawn, inner, source];
    assert_eq!(
        problems_of(Lint::TypeMismatch, &sources),
        found(&[
            (5, "self.Class"),
            (6, "Class"),
            (9, "Class"),
            (11, "C"),
            (12, "Other.Class"),
            (14, "default.Class"),
            (16, "P.Class"),
            (19, "P.Outer"),
        ])
    );
    let p = project(&sources);
    assert_eq!(
        messages(&p, p.class("T").unwrap(), Lint::TypeMismatch)[0],
        "a `class<T>` can't be assigned to a `int`"
    );
}

#[test]
fn outer_is_of_the_class_its_within() {
    let source = "class T extends Object within Pawn;\n\
        function F() { local Pawn P; local Actor A; P = Outer; A = Outer; }\n";
    let sources = [TYPED_OBJECT, TYPED_ACTOR, TYPED_PAWN, source];
    assert_eq!(problems_of(Lint::TypeMismatch, &sources), found(&[]));
    // Outside a class that's `within` one, it's an `Object`.
    let source = "class T extends Object;\nfunction F() { local Pawn P; P = Outer; }\n";
    let sources = [TYPED_OBJECT, TYPED_ACTOR, TYPED_PAWN, source];
    assert_eq!(
        problems_of(Lint::TypeMismatch, &sources),
        found(&[(2, "Outer")])
    );
}

#[test]
fn types_it_cant_know_arent_checked() {
    // The parent isn't in the project: the locals' types are still known,
    // but not which operators there are.
    let source = "class T extends Missing;\n\
        function F() { local name N; local string S; local byte B; local int I; N = S; B = I + I; B += I; Gone += 1; }\n";
    let sources = [TYPED_OBJECT, source];
    assert_eq!(
        problems_of(Lint::TypeMismatch, &sources),
        found(&[(2, "S")])
    );
    assert_eq!(problems_of(Lint::ImplicitNarrowing, &sources), found(&[]));
    // Nor are arrays, delegates' functions, or classes outside the project.
    let source = "class T extends Object;\n\
        var int Static[4];\n\
        function F() { local array<int> D; local Unknown U; local Object O; D = D; U = O; O = U; }\n";
    assert_eq!(
        problems_of(Lint::TypeMismatch, &[TYPED_OBJECT, source]),
        found(&[])
    );
}

#[test]
fn whole_arrays_fit_only_arrays_of_the_same_kind() {
    let items = "class Item extends Object;\n";
    let big = "class Big extends Item;\n";
    let source = "class T extends Object;\n\
        var array<int> Ints;\n\
        var array<float> Floats;\n\
        var array<Item> Items;\n\
        var array<Big> Bigs;\n\
        var array<int> Pair[2];\n\
        var int Fixed[3];\n\
        function Take(array<Item> A) {}\n\
        function TakeOut(out array<Item> A) {}\n\
        function array<int> Give() { return Fixed; }\n\
        function Total() { local int I; local float F; local string S;\n\
        \x20   Ints = Floats;\n\
        \x20   Ints = Ints;\n\
        \x20   Ints = 1;\n\
        \x20   I = Ints;\n\
        \x20   Take(Bigs);\n\
        \x20   TakeOut(Bigs);\n\
        \x20   Take(Ints);\n\
        \x20   Take(None);\n\
        \x20   Pair[0] = I;\n\
        \x20   Pair = Fixed;\n\
        \x20   I = ArrayCount(Fixed) + ArrayCount(Pair);\n\
        \x20   I = ArrayCount(Ints);\n\
        \x20   I = ArrayCount(I);\n\
        \x20   I = ArrayCount(Fixed[0]);\n\
        }\n";
    let sources = [TYPED_OBJECT, items, big, source];
    assert_eq!(
        problems_of(Lint::TypeMismatch, &sources),
        found(&[
            (10, "Fixed"),
            (12, "Floats"),
            (14, "1"),
            (15, "Ints"),
            (23, "Ints"),
            (24, "I"),
            (25, "Fixed[0]"),
            (18, "Ints"),
            (19, "None"),
        ])
    );
}

#[test]
fn operators_are_the_overload_ucc_picks() {
    let object = "class Object;\n\
        struct Vector { var float X, Y, Z; };\n\
        struct Rotator { var int Pitch, Yaw, Roll; };\n\
        struct Plane extends Vector { var float W; };\n\
        struct Box extends Plane { var float V; };\n\
        struct Loop1 extends Loop2 { var int A; };\n\
        struct Loop2 extends Loop1 { var int B; };\n\
        enum EColor { C_Red };\n\
        const HALF = 0.5;\n\
        const LABEL = \"x\";\n\
        native static final preoperator int - ( int A );\n\
        native static final preoperator float - ( float A );\n\
        native static final operator(16) int - ( int A, int B );\n\
        native static final operator(18) int % ( int A, int B );\n\
        native static final operator(16) float * ( float A, int B );\n\
        native static final operator(16) float * ( int A, float B );\n\
        native static final operator(24) bool == ( Object A, Object B );\n\
        native static final operator(20) Vector + ( Vector A, Vector B );\n\
        native static final operator(34) byte += ( out byte A, byte B );\n\
        native static final postoperator int ++ ( out int A );\n\
        native static final operator(24) bool ~= ( Missing A, Missing B );\n\
        native static final operator(20) int ** ( int A[2], int B );\n\
        function Object CreateDataObject( class<Object> C, string Name );\n\
        function NoResult();\n";
    let pawn = "class Pawn extends Object;\nvar int Health;\n";
    let source = "class T extends Pawn;\n\
        var int Arr[4];\n\
        function F()\n\
        {\n\
        \x20   local int I; local float Fl; local byte Bt; local bool B; local name N; local string S;\n\
        \x20   local Vector V; local Plane Pl; local Box Bx; local Loop1 L1; local EColor C; local Pawn P;\n\
        \x20   N = -I;\n\
        \x20   N = -Fl;\n\
        \x20   Bt = -Bt;\n\
        \x20   N = -HALF;\n\
        \x20   N = LABEL;\n\
        \x20   V = rot(1, 2, 3);\n\
        \x20   Arr = 1;\n\
        \x20   N = P.default.Health;\n\
        \x20   N = default.Health;\n\
        \x20   N = I.default.Health;\n\
        \x20   P = CreateDataObject(class'Pawn', \"a\");\n\
        \x20   N = class'Pawn'.static.Thing();\n\
        \x20   N = V + V;\n\
        \x20   V = Bx;\n\
        \x20   Pl = L1;\n\
        \x20   I += 1;\n\
        \x20   N = P == P;\n\
        \x20   N = P == 1;\n\
        \x20   N = Fl % I;\n\
        \x20   N = P ~= P;\n\
        \x20   N = I * I;\n\
        \x20   Bt = C;\n\
        \x20   N = I ** I;\n\
        \x20   N = B;\n\
        \x20   N = I++;\n\
        \x20   N = (I += 1);\n\
        \x20   N = V + Pl;\n\
        }\n\
        function NoResult() { return 1; }\n";
    let sources = [object, pawn, source];
    assert_eq!(
        problems_of(Lint::TypeMismatch, &sources),
        found(&[
            (7, "-I"),
            (8, "-Fl"),
            (10, "-HALF"),
            (12, "rot(1, 2, 3)"),
            (13, "1"),
            (14, "P.default.Health"),
            (15, "default.Health"),
            (19, "V + V"),
            (21, "L1"),
            (22, "1"),
            (23, "P == P"),
            (25, "Fl % I"),
            (30, "B"),
            (31, "I++"),
            (32, "1"),
            (33, "V + Pl"),
            // An operator no overload takes is reported after the places.
            (24, "P == 1"),
            (29, "I ** I"),
        ])
    );
    assert_eq!(
        problems_of(Lint::ImplicitNarrowing, &sources),
        found(&[(9, "-Bt")])
    );
}

#[test]
fn object_references_that_several_objects_match() {
    let pawn = "class Pawn extends Actor;\n\
        function F()\n\
        {\n\
        \x20   Play(Sound'Snd.Fire');\n\
        \x20   Play(Sound'Snd.Tank1.Fire');\n\
        \x20   Play(Sound'MyPkg.Fire');\n\
        \x20   Spawn(class'Snd.Fire');\n\
        }\n\
        defaultproperties\n\
        {\n\
        \x20   Sounds(0)=SoundGroup'Snd.Fire'\n\
        \x20   Pair=(S=Sound'Snd.Fire')\n\
        \x20   List=(Sound'Snd.Fire',Sound'Snd.Other')\n\
        \x20   Begin Object Class=Thing Name=T\n\
        \x20       S=Sound'Snd.Fire'\n\
        \x20   End Object\n\
        }\n";
    let files = vec![(
        Origin {
            root: 0,
            package: Some("MyPkg".to_string()),
            path: PathBuf::from("Pawn.uc"),
        },
        parse_program(pawn).unwrap().symbols,
    )];
    let p = Project::build(files);
    let class = p.classes().next().unwrap();
    let library = usagi_runtime::NoLibrary;
    // `Fire` is in two groups of `Snd`, and in `MyPkg`, the class's own.
    let objects = |_class: &str, path: &str| -> Option<Vec<String>> {
        Some(match path.to_lowercase().as_str() {
            "snd.fire" | "mypkg.fire" => vec!["Snd.Tank1.Fire".into(), "Snd.Tank2.Fire".into()],
            _ => vec![path.to_string()],
        })
    };
    let found = |context: &project_lint::Context| -> Vec<(usize, String)> {
        project_lint::lint_in(context, class, pawn)
            .into_iter()
            .filter(|e| e.lint == Some(Lint::AmbiguousObjectReference))
            .map(|e| {
                (
                    e.span.line.unwrap(),
                    pawn[e.span.start..e.span.end].to_string(),
                )
            })
            .collect()
    };
    // Without the game's packages, nothing can be told.
    assert!(found(&project_lint::Context::new(&p, &library)).is_empty());
    let context = project_lint::Context::new(&p, &library).with_objects(&objects);
    let fire = || "Snd.Fire".to_string();
    assert_eq!(
        found(&context),
        [
            (4, fire()),
            (11, fire()),
            (12, fire()),
            (13, fire()),
            (15, fire())
        ]
    );
    let error = project_lint::lint_in(&context, class, pawn).remove(0);
    assert_eq!(
        error.message,
        "`Sound'Snd.Fire'` matches 2 objects (Snd.Tank1.Fire, Snd.Tank2.Fire), and UCC \
         takes whichever it loaded last: write the full path of the one meant"
    );
    assert!(!Lint::AmbiguousObjectReference.is_opt_in());
}

#[test]
fn an_ambiguous_reference_offers_each_object_its_full_path_finds_alone() {
    let pawn = "class Pawn extends Object;\n\
        defaultproperties\n\
        {\n\
        \x20   S=Sound'Snd.Bang'\n\
        }\n";
    let p = project(&[pawn]);
    let class = p.classes().next().unwrap();
    let library = usagi_runtime::NoLibrary;
    // `Snd.Bang` itself, which the others still match; `Snd.A.Bang`, found
    // alone; and `Snd.B.Bang`, which `Snd.B.C.Bang` matches too.
    let objects = |_class: &str, path: &str| -> Option<Vec<String>> {
        let all = |paths: &[&str]| Some(paths.iter().map(|p| p.to_string()).collect());
        match path {
            "Snd.Bang" => all(&["Snd.Bang", "Snd.A.Bang", "Snd.B.Bang", "Snd.B.C.Bang"]),
            "Snd.A.Bang" | "Snd.B.C.Bang" => all(&[path]),
            "Snd.B.Bang" => all(&["Snd.B.Bang", "Snd.B.C.Bang"]),
            _ => None,
        }
    };
    let context = project_lint::Context::new(&p, &library).with_objects(&objects);
    let error = project_lint::lint_in(&context, class, pawn).remove(0);
    assert_eq!(error.lint, Some(Lint::AmbiguousObjectReference));
    assert!(error.fix.is_none());
    let choices: Vec<_> = (error.choices.iter())
        .map(|fix| {
            assert_eq!(fix.applicability, Applicability::Unsafe);
            let (fixed, _) = usagi_core::fix::apply(pawn, [fix]);
            (
                fix.title.as_str(),
                fixed.lines().nth(3).unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        choices,
        [
            (
                "Use `Sound'Snd.A.Bang'`",
                "    S=Sound'Snd.A.Bang'".to_string()
            ),
            (
                "Use `Sound'Snd.B.C.Bang'`",
                "    S=Sound'Snd.B.C.Bang'".to_string()
            ),
        ]
    );
}

#[test]
fn object_references_that_no_object_matches() {
    let pawn = "class Pawn extends Actor;\n\
        function F()\n\
        {\n\
        \x20   Play(Sound'Snd.Fire');\n\
        \x20   Play(Sound'Snd.Fier');\n\
        \x20   Play(Sound'Nowhere.Fire');\n\
        \x20   Play(Sound'Fire');\n\
        \x20   Play(Sound'MyPkg.Gone');\n\
        \x20   Play(Sound'OtherPkg.Gone');\n\
        \x20   Spawn(class'Snd.Nothing');\n\
        }\n\
        defaultproperties\n\
        {\n\
        \x20   S=Sound'Snd.Groups.Fier'\n\
        }\n";
    let other = "class Other extends Actor;\n";
    let origin = |package: &str, path: &str| Origin {
        root: 0,
        package: Some(package.to_string()),
        path: PathBuf::from(path),
    };
    let p = Project::build(vec![
        (
            origin("MyPkg", "Pawn.uc"),
            parse_program(pawn).unwrap().symbols,
        ),
        (
            origin("OtherPkg", "Other.uc"),
            parse_program(other).unwrap().symbols,
        ),
    ]);
    let class = p.classes().next().unwrap();
    let library = usagi_runtime::NoLibrary;
    // `Snd` has `Fire`, and nothing else; no other package can be found.
    let objects = |_class: &str, path: &str| -> Option<Vec<String>> {
        let (package, _) = path.split_once('.')?;
        (package == "Snd").then(|| match path {
            "Snd.Fire" => vec![path.to_string()],
            _ => Vec::new(),
        })
    };
    let found = |context: &project_lint::Context| -> Vec<(usize, String, String)> {
        project_lint::lint_in(context, class, pawn)
            .into_iter()
            .filter(|e| e.lint == Some(Lint::UnresolvedObjectReference))
            .map(|e| {
                assert_eq!(e.severity, usagi_core::ProgramErrorSeverity::Error);
                (
                    e.span.line.unwrap(),
                    pawn[e.span.start..e.span.end].to_string(),
                    e.message,
                )
            })
            .collect()
    };
    // Without the game's packages, nothing can be told.
    assert!(found(&project_lint::Context::new(&p, &library)).is_empty());
    let context = project_lint::Context::new(&p, &library).with_objects(&objects);
    // Not a path with no package, nor the class's own package or another
    // the project has source for, nor a class.
    assert_eq!(
        found(&context),
        [
            (
                5,
                "Snd.Fier".to_string(),
                "`Sound'Snd.Fier'` matches no object: `Snd` has no `Sound` of that name"
                    .to_string()
            ),
            (
                6,
                "Nowhere.Fire".to_string(),
                "`Sound'Nowhere.Fire'` matches no object: package `Nowhere` can't be found"
                    .to_string()
            ),
            (
                14,
                "Snd.Groups.Fier".to_string(),
                "`Sound'Snd.Groups.Fier'` matches no object: `Snd` has no `Sound` of that name"
                    .to_string()
            ),
        ]
    );
    assert!(!Lint::UnresolvedObjectReference.is_opt_in());
}

// R023 unused-const.

/// The names of the consts R023 reports in the class named `class`, in
/// order.
fn unused_consts(sources: &[&str], class: &str) -> Vec<String> {
    let p = project(sources);
    let class = p.class(class).unwrap();
    let table = p.table(class);
    project_lint::check(&p, class)
        .into_iter()
        .filter(|e| e.lint == Some(Lint::UnusedConst))
        .map(|e| {
            assert_eq!(e.severity, Lint::UnusedConst.severity());
            // Without the source, there's no fix.
            assert!(e.fix.is_none());
            let (_, symbol) = table
                .iter()
                .find(|(_, s)| s.span.start == e.span.start)
                .expect("the span is a const's name");
            symbol.name.as_str().to_string()
        })
        .collect()
}

const CONSTS: &str = "class Consts extends Object;\n\
    const UNUSED = 1;\n\
    const READ = 2;\n\
    const SIZE = 3;\n\
    const MEMBER_SIZE = 4;\n\
    const LOCAL_SIZE = 5;\n\
    const IN_STATE = 6;\n\
    const BY_CHILD = 7;\n\
    const BY_MEMBER = 8;\n\
    const BY_UNKNOWN = 9;\n\
    const WRITTEN = 10;\n\
    const IN_CONDITION = 11;\n\
    var int Slots[SIZE];\n\
    struct S { var int A[MEMBER_SIZE]; };\n\
    function F() {\n\
    \x20   const LOCAL = 1;\n\
    \x20   const LOCAL_USED = 2;\n\
    \x20   local int L[LOCAL_SIZE];\n\
    \x20   L[0] = READ + LOCAL_USED;\n\
    \x20   WRITTEN = 1;\n\
    }\n\
    replication { reliable if (IN_CONDITION > 0) Slots; }\n\
    state St {\n\
    \x20   const STATE_UNUSED = 1;\n\
    Begin:\n\
    \x20   Sleep(IN_STATE);\n\
    }\n";

const CONSTS_USER: &str = "class ConstUser extends Consts;\n\
    const OWN = 1;\n\
    function G(Consts C, Object O) {\n\
    \x20   local int L;\n\
    \x20   L = BY_CHILD + C.BY_MEMBER + O.BY_UNKNOWN;\n\
    }\n";

#[test]
fn consts_nothing_uses() {
    // Not reported: consts read in code (in a function, state code, or the
    // replication block), in a static array's size (a variable's, a struct
    // member's or a local's), by a subclass, through an object of the class,
    // or by name where what it's a member of isn't known (`O`, an `Object`,
    // doesn't declare it). An assignment, which doesn't compile, keeps it.
    assert_eq!(
        unused_consts(&[OBJECT, CONSTS, CONSTS_USER], "Consts"),
        ["UNUSED", "LOCAL", "STATE_UNUSED"]
    );
    assert_eq!(
        unused_consts(&[OBJECT, CONSTS, CONSTS_USER], "ConstUser"),
        ["OWN"]
    );
    // Without the subclass, what only it used is unused.
    assert_eq!(
        unused_consts(&[OBJECT, CONSTS], "Consts"),
        [
            "UNUSED",
            "BY_CHILD",
            "BY_MEMBER",
            "BY_UNKNOWN",
            "LOCAL",
            "STATE_UNUSED"
        ]
    );
}

#[test]
fn consts_of_native_and_incomplete_classes() {
    // A native class's consts are exported to C++.
    assert_eq!(
        unused_consts(
            &[OBJECT, "class Nat extends Object native;\nconst X = 1;\n"],
            "Nat"
        ),
        Vec::<String>::new()
    );
    // A class whose parent isn't in the project: nothing there can use its
    // consts.
    assert_eq!(
        unused_consts(
            &[OBJECT, "class Orphan extends Missing;\nconst X = 1;\n"],
            "Orphan"
        ),
        ["X"]
    );
    // A use in such a class of a name it may inherit keeps the consts of
    // that name.
    let user = "class OrphanUser extends Missing;\n\
        function F() { local int L; L = X; }\n";
    assert_eq!(
        unused_consts(
            &[OBJECT, "class Q extends Object;\nconst X = 1;\n", user],
            "Q"
        ),
        Vec::<String>::new()
    );
}

/// The last source with R023's fixes applied, and the consts reported
/// without a fix.
fn remove_unused_consts(sources: &[&str]) -> (String, Vec<String>) {
    let p = project(sources);
    let last = sources.last().unwrap();
    let class = p.classes().last().unwrap();
    let errors: Vec<_> = project_lint::lint(&p, class, last)
        .into_iter()
        .filter(|e| e.lint == Some(Lint::UnusedConst))
        .collect();
    let fixes: Vec<_> = errors.iter().filter_map(|e| e.fix.clone()).collect();
    for fix in &fixes {
        assert_eq!(fix.applicability, Applicability::Safe);
        assert!(fix.title.starts_with("Remove the const `"));
    }
    let unfixed = errors
        .iter()
        .filter(|e| e.fix.is_none())
        .map(|e| last[e.span.start..e.span.end].to_string())
        .collect();
    (usagi_core::fix::apply(last, &fixes).0, unfixed)
}

#[test]
fn removing_unused_consts() {
    let source = "class Q extends Object;\n\
        const A = 1;\n\
        const USED = 2;\n\
        \x20   const B = \"text\";\n\
        const C = 3; // a comment\n\
        const D = 4; const E = 5;\n\
        // usagi: ignore[R023]\n\
        const F = 6;\n\
        function G() {\n\
        \x20   local int L;\n\
        \x20   const H = 7;\n\
        \x20   L = USED;\n\
        }\n";
    let (fixed, unfixed) = remove_unused_consts(&[OBJECT, source]);
    assert_eq!(
        fixed,
        "class Q extends Object;\n\
        const USED = 2;\n\
        const C = 3; // a comment\n\
        const D = 4; const E = 5;\n\
        // usagi: ignore[R023]\n\
        const F = 6;\n\
        function G() {\n\
        \x20   local int L;\n\
        \x20   L = USED;\n\
        }\n"
    );
    // A comment on the line, or another declaration, keeps it.
    assert_eq!(unfixed, ["C", "D", "E"]);
}

#[test]
fn an_unused_const_says_so() {
    let source = "class Q extends Object;\nconst X = 1;\n";
    let p = project(&[OBJECT, source]);
    let class = p.class("Q").unwrap();
    let errors = project_lint::lint(&p, class, source);
    assert_eq!(errors.len(), 1);
    assert_eq!(
        errors[0].message,
        "`X` is never used: nothing in the project refers to it"
    );
    assert_eq!(errors[0].span.line, Some(2));
}

#[test]
fn a_states_const_used_by_a_subclasss_state() {
    // The compiler looks a name up through the state, and the state it
    // overrides: a subclass's state may use its parent's state's consts.
    let parent = "class P extends Object;\n\
        state S { const DELAY = 1; }\n\
        function F() { const STEP = 2; }\n";
    let child = "class C extends P;\n\
        state S { Begin: Sleep(DELAY); }\n\
        function F() { local int L; L = STEP; }\n";
    assert_eq!(
        unused_consts(&[OBJECT, parent, child], "P"),
        Vec::<String>::new()
    );
    assert_eq!(unused_consts(&[OBJECT, parent], "P"), ["DELAY", "STEP"]);
}

// P002 could-be-const.

/// The `(name, message)` of each P002 problem in the last source.
fn consts(sources: &[&str]) -> Vec<(String, String)> {
    let p = project(sources);
    let last = sources.last().unwrap();
    let class = p.classes().last().unwrap();
    project_lint::lint(&p, class, last)
        .into_iter()
        .filter(|e| e.lint == Some(Lint::CouldBeConst))
        .map(|e| (last[e.span.start..e.span.end].to_string(), e.message))
        .collect()
}

/// The names of the variables of the last source that could be consts.
fn const_names(sources: &[&str]) -> Vec<String> {
    consts(sources).into_iter().map(|(name, _)| name).collect()
}

const CORE: &str = "class Object;\n\
    struct Vector { var float X, Y, Z; };\n\
    struct Rotator { var int Pitch, Yaw, Roll; };\n\
    struct Range { var float Min, Max; };\n\
    enum EColor { C_Red, C_Blue };\n\
    native function GetAxes(rotator A, out vector X, out vector Y, out vector Z);\n\
    native function Log(coerce string S);\n";

const GUN: &str = "class Gun extends Object;\n\
    var float Speed;\n\
    var int Ammo;\n\
    var bool bAuto;\n\
    var byte Mode;\n\
    var string Label;\n\
    var name Kind;\n\
    var vector Offset;\n\
    var rotator Aim;\n\
    var range Spread;\n\
    var int Logged;\n\
    var int Unset;\n\
    var int Assigned;\n\
    var int Compound;\n\
    var int Stepped;\n\
    var int StepStatement;\n\
    var vector Moved;\n\
    var vector Axis;\n\
    var int Indexed[2];\n\
    var array<int> Dynamic;\n\
    var int ReadDefault;\n\
    var int WrittenDefault;\n\
    var() int Editable;\n\
    var config int Configured;\n\
    var localized string Text;\n\
    var travel int Traveled;\n\
    var int Replicated;\n\
    var Object Thing;\n\
    var EColor Color;\n\
    var int Overridden;\n\
    var int SetByOther;\n\
    var vector NudgedByOther;\n\
    var int DefaultReadByOther;\n\
    var int GivenToUnknown;\n\
    replication { reliable if (true) Replicated; }\n\
    function F()\n\
    {\n\
    \x20   local vector Y, Z;\n\
    \x20   local int I;\n\
    \x20   Assigned = 1;\n\
    \x20   Compound += 1;\n\
    \x20   I = Stepped++;\n\
    \x20   StepStatement++;\n\
    \x20   Moved.X = 1;\n\
    \x20   GetAxes(Aim, Axis, Y, Z);\n\
    \x20   Log(Logged);\n\
    \x20   I = Default.ReadDefault;\n\
    \x20   Default.WrittenDefault = 2;\n\
    \x20   Mystery(GivenToUnknown);\n\
    \x20   I = Speed + Ammo + Mode + Offset.X + Spread.Min;\n\
    \x20   if (bAuto) Log(Label $ Kind);\n\
    }\n\
    defaultproperties\n\
    {\n\
    \x20   Speed=5\n\
    \x20   Ammo=30\n\
    \x20   bAuto=True\n\
    \x20   Mode=2\n\
    \x20   Label=\"Rifle \\\"X\\\" \\\\\"\n\
    \x20   Kind=Rifle\n\
    \x20   Offset=(X=1,Y=-2.5,Z=0.125)\n\
    \x20   Aim=(Yaw=16384)\n\
    \x20   Spread=(Min=0.5,Max=2)\n\
    \x20   Logged=7\n\
    \x20   Assigned=1\n\
    \x20   Compound=1\n\
    \x20   Stepped=1\n\
    \x20   StepStatement=1\n\
    \x20   Moved=(X=1)\n\
    \x20   Axis=(X=1)\n\
    \x20   Indexed(0)=1\n\
    \x20   Dynamic(0)=1\n\
    \x20   ReadDefault=1\n\
    \x20   WrittenDefault=1\n\
    \x20   Editable=1\n\
    \x20   Configured=1\n\
    \x20   Text=\"Hi\"\n\
    \x20   Traveled=1\n\
    \x20   Replicated=1\n\
    \x20   Thing=Object'Core.Object'\n\
    \x20   Color=C_Blue\n\
    \x20   Overridden=1\n\
    \x20   SetByOther=1\n\
    \x20   NudgedByOther=(X=1)\n\
    \x20   DefaultReadByOther=1\n\
    \x20   GivenToUnknown=1\n\
    }\n";

const GUN_USER: &str = "class Shooter extends Object;\n\
    function F(Gun G)\n\
    {\n\
    \x20   local int I;\n\
    \x20   G.SetByOther = 2;\n\
    \x20   G.NudgedByOther.X = 2;\n\
    \x20   I = class'Gun'.default.DefaultReadByOther;\n\
    }\n";

const GUN_CHILD: &str = "class Pistol extends Gun;\n\
    defaultproperties\n\
    {\n\
    \x20   Overridden=2\n\
    }\n";

#[test]
fn variables_only_their_defaults_set() {
    assert_eq!(
        const_names(&[CORE, GUN_USER, GUN_CHILD, GUN]),
        [
            "Speed", "Ammo", "bAuto", "Mode", "Label", "Kind", "Offset", "Aim", "Logged"
        ]
    );
}

#[test]
fn the_message_gives_the_const() {
    let messages: Vec<String> = consts(&[CORE, GUN_USER, GUN_CHILD, GUN])
        .into_iter()
        .map(|(_, message)| message)
        .collect();
    let literal = |message: &str| {
        let start = message.find("`const ").unwrap() + 1;
        let end = start + message[start..].find(";`").unwrap();
        message[start..end].to_string()
    };
    assert_eq!(
        messages.iter().map(|m| literal(m)).collect::<Vec<_>>(),
        [
            "const SPEED = 5.0",
            "const AMMO = 30",
            "const AUTO = true",
            "const MODE = 2",
            "const LABEL = \"Rifle \\\"X\\\" \\\\\"",
            "const KIND = 'Rifle'",
            "const OFFSET = vect(1.0, -2.5, 0.125)",
            "const AIM = rot(0, 16384, 0)",
            "const LOGGED = 7",
        ]
    );
    assert_eq!(
        messages[0],
        "`Speed` is only set in `defaultproperties`, and never changed: it could be \
         `const SPEED = 5.0;`, which takes no space in each object"
    );
    assert!(
        messages[2]
            .ends_with("; it's always `true`, so code that tests it always goes the same way"),
        "{}",
        messages[2]
    );
}

#[test]
fn could_be_const_leaves_out() {
    // Without the whole chain, a parent's code may change it.
    let orphan = "class Orphan extends Missing;\nvar int A;\ndefaultproperties\n{\n    A=1\n}\n";
    assert!(const_names(&[CORE, orphan]).is_empty());
    // Native code may change a native class's variables.
    let native = "class N extends Object native;\nvar int A;\ndefaultproperties\n{\n    A=1\n}\n";
    assert!(const_names(&[CORE, native]).is_empty());
    // A `Begin Object` block's property is matched by name.
    let gun = "class Gun extends Object;\nvar int A;\nvar int B;\n\
        defaultproperties\n{\n    A=1\n    B=1\n}\n";
    let maker = "class Maker extends Object;\n\
        defaultproperties\n{\n    Begin Object Class=Gun Name=G\n        A=2\n    End Object\n}\n";
    assert_eq!(const_names(&[CORE, maker, gun]), ["B"]);
    // A use of a member of something whose type isn't known may be of any
    // variable of that name.
    let user =
        "class User extends Object;\nfunction F() { Mystery().A = 2; X = Unknown.default.B; }\n";
    assert!(const_names(&[CORE, user, gun]).is_empty());
    // An argument that isn't `out` doesn't change it; a cast isn't a call.
    let cast = "class Gun extends Object;\nvar int A;\n\
        function F() { local Object O; O = Gun(A); }\n\
        defaultproperties\n{\n    A=1\n}\n";
    assert_eq!(const_names(&[CORE, cast]), ["A"]);
    // A suppression comment works as for other project lints.
    let quiet = "class Q extends Object;\n// usagi: ignore[P002]\nvar int A;\n\
        defaultproperties\n{\n    A=1\n}\n";
    assert!(const_names(&[CORE, quiet]).is_empty());
}

#[test]
fn could_be_const_needs_a_literal() {
    let core = format!("{CORE}struct Plane {{ var float X, W; }};\n");
    let gun = "class Gun extends Object;\n\
        var bool bOff;\n\
        var float Huge;\n\
        var vector Far;\n\
        var Plane Flat;\n\
        var name Quoted;\n\
        defaultproperties\n\
        {\n\
        \x20   bOff=False\n\
        \x20   Huge=1e39\n\
        \x20   Far=(X=1e39)\n\
        \x20   Flat=(W=1)\n\
        \x20   Quoted=\"Rif'le\"\n\
        }\n";
    // A float too big to hold has no literal; nor has a struct but
    // `Object`'s `Vector`, `Rotator` and `Range`, nor a name with a quote.
    assert_eq!(const_names(&[&core, gun]), ["bOff"]);
    // A `Vector` of another class's isn't the one `vect` makes.
    let own = "class Own extends Object;\n\
        struct Vector { var float X, Y, Z; };\n\
        var Vector V;\n\
        defaultproperties\n{\n    V=(X=1)\n}\n";
    assert!(const_names(&[CORE, own]).is_empty());
}

/// The last source with P002's fixes applied, and the names of the
/// variables reported without one.
fn make_consts(sources: &[&str]) -> (String, Vec<String>) {
    let p = project(sources);
    let last = sources.last().unwrap();
    let class = p.classes().last().unwrap();
    let errors: Vec<_> = project_lint::lint(&p, class, last)
        .into_iter()
        .filter(|e| e.lint == Some(Lint::CouldBeConst))
        .collect();
    let fixes: Vec<_> = errors.iter().filter_map(|e| e.fix.as_ref()).collect();
    for fix in &fixes {
        assert_eq!(fix.applicability, Applicability::Unsafe);
    }
    let unfixed = (errors.iter())
        .filter(|e| e.fix.is_none())
        .map(|e| last[e.span.start..e.span.end].to_string())
        .collect();
    (usagi_core::fix::apply(last, fixes).0, unfixed)
}

/// [`make_consts`] again until nothing changes: each fix takes the lines
/// from the declaration to `defaultproperties`, so one is applied a time.
fn make_all_consts(sources: &[&str]) -> String {
    let (head, last) = sources.split_at(sources.len() - 1);
    let mut text = last[0].to_string();
    loop {
        let mut all = head.to_vec();
        all.push(&text);
        let (fixed, _) = make_consts(&all);
        if fixed == text {
            return text;
        }
        text = fixed;
    }
}

#[test]
fn making_a_variable_a_const() {
    let gun = "class Gun extends Object;\n\
        var float Speed; // how fast\n\
        var bool bUseFlash;\n\
        var int A, MaxAmmo, C;\n\
        var int First, Last;\n\
        function F(Gun G)\n\
        {\n\
        \x20   local float X;\n\
        \x20   X = Speed * Self.Speed + G.Speed + MaxAmmo + First + Last;\n\
        \x20   if (bUseFlash) X = 0;\n\
        \x20   A = 1;\n\
        \x20   C = 1;\n\
        }\n\
        defaultproperties\n\
        {\n\
        \x20   Speed=5\n\
        \x20   bUseFlash=True\n\
        \x20   MaxAmmo=30\n\
        \x20   First=1\n\
        \x20   Last=2\n\
        }\n";
    assert_eq!(make_consts(&[CORE, gun]).1, Vec::<String>::new());
    assert_eq!(
        make_all_consts(&[CORE, gun]),
        "class Gun extends Object;\n\
        const SPEED = 5.0; // how fast\n\
        const USE_FLASH = true;\n\
        var int A, C;\n\
        const MAX_AMMO = 30;\n\
        const LAST = 2;\n\
        const FIRST = 1;\n\
        function F(Gun G)\n\
        {\n\
        \x20   local float X;\n\
        \x20   X = SPEED * Self.SPEED + G.SPEED + MAX_AMMO + FIRST + LAST;\n\
        \x20   if (USE_FLASH) X = 0;\n\
        \x20   A = 1;\n\
        \x20   C = 1;\n\
        }\n\
        defaultproperties\n\
        {\n\
        }\n"
    );
}

#[test]
fn a_const_fix_only_in_one_file() {
    // Another class reads it: the fix, in one file, can't rename that.
    let gun = "class Gun extends Object;\nvar int Ammo;\n\
        defaultproperties\n{\n    Ammo=1\n}\n";
    let user = "class User extends Object;\nfunction int F(Gun G) { return G.Ammo; }\n";
    assert_eq!(make_consts(&[CORE, user, gun]).1, ["Ammo"]);
    // A subclass reads it.
    let child = "class Pistol extends Gun;\nfunction int F() { return Ammo; }\n";
    assert_eq!(make_consts(&[CORE, child, gun]).1, ["Ammo"]);
    // A comment on its `defaultproperties` line would be lost.
    let commented = "class Gun extends Object;\nvar int Ammo;\n\
        defaultproperties\n{\n    Ammo=1 // full\n}\n";
    assert_eq!(make_consts(&[CORE, commented]).1, ["Ammo"]);
    // A comment in a declaration of several names.
    let several = "class Gun extends Object;\nvar int A, /* x */ Ammo;\n\
        function F() { A = 1; }\n\
        defaultproperties\n{\n    Ammo=1\n}\n";
    assert_eq!(make_consts(&[CORE, several]).1, ["Ammo"]);
    // The new name is a local's where it's used.
    let taken = "class Gun extends Object;\nvar int MaxAmmo;\n\
        function int F() { local int MAX_AMMO; return MaxAmmo; }\n\
        defaultproperties\n{\n    MaxAmmo=1\n}\n";
    assert_eq!(make_consts(&[CORE, taken]).1, ["MaxAmmo"]);
}

#[test]
fn variables_nothing_sets() {
    let gun = "class Gun extends Object;\n\
        var int Count;\n\
        var bool bReady;\n\
        var string Label;\n\
        var name Kind;\n\
        var vector Offset;\n\
        var int ReadElsewhere;\n\
        var int Unused;\n\
        function F()\n\
        {\n\
        \x20   if (bReady) Log(Count $ Label $ Kind $ Offset.X);\n\
        }\n";
    let user = "class User extends Object;\nfunction int F(Gun G) { return G.ReadElsewhere; }\n";
    let found = consts(&[CORE, user, gun]);
    let messages: Vec<&str> = found.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(
        messages,
        [
            "`Count` is never set, so it's always `0`: it could be `const COUNT = 0;`, which \
             takes no space in each object",
            "`bReady` is never set, so it's always `false`: it could be `const READY = false;`, \
             which takes no space in each object; code that tests it always goes the same way",
            "`Label` is never set, so it's always `\"\"`: it could be `const LABEL = \"\";`, \
             which takes no space in each object",
            "`Kind` is never set, so it's always `'None'`: it could be `const KIND = 'None';`, \
             which takes no space in each object",
            "`Offset` is never set, so it's always `vect(0.0, 0.0, 0.0)`: it could be \
             `const OFFSET = vect(0.0, 0.0, 0.0);`, which takes no space in each object",
            "`ReadElsewhere` is never set, so it's always `0`: it could be \
             `const READ_ELSEWHERE = 0;`, which takes no space in each object",
        ]
    );
    // Another class reads `ReadElsewhere`, so it has no fix; nothing reads
    // `Unused`, which is R021's.
    assert_eq!(make_consts(&[CORE, user, gun]).1, ["ReadElsewhere"]);
}

#[test]
fn making_a_const_of_a_variable_nothing_sets() {
    // No `defaultproperties`, and the file ends on the declaration's line.
    let gun = "class Gun extends Object;\n\
        function int F() { return Count + Other; }\n\
        var int Other, Count;";
    assert_eq!(
        make_all_consts(&[CORE, gun]),
        "class Gun extends Object;\n\
        function int F() { return COUNT + OTHER; }\n\
        const OTHER = 0;\n\
        const COUNT = 0;"
    );
}

#[test]
fn a_formatted_file_stays_formatted_after_the_fix() {
    let core = "class Object;\n\
        struct Vector { var float X, Y, Z; };\n\
        struct Rotator { var int Pitch, Yaw, Roll; };\n";
    let gun = "class Gun extends Object;\n\
        var float Speed; // how fast\n\
        var bool bUseFlash;\n\
        var int A, MaxAmmo, C;\n\
        var Vector Offset;\n\
        var Rotator Aim;\n\
        var int Count;\n\
        function F()\n\
        {\n\
        \x20   local float X;\n\
        \x20   X = Speed + MaxAmmo + Offset.X + Aim.Yaw + Count;\n\
        \x20   if (bUseFlash) { X = 0; }\n\
        \x20   A = 1;\n\
        \x20   C = 1;\n\
        }\n\
        defaultproperties\n\
        {\n\
        \x20   Speed=5\n\
        \x20   bUseFlash=true\n\
        \x20   MaxAmmo=30\n\
        \x20   Offset=(X=1,Y=-2,Z=3)\n\
        \x20   Aim=(Yaw=100)\n\
        }\n";
    let options = usagi_core::format::FormatOptions::default();
    let formatted = usagi_core::format::format_text(gun, &options).unwrap();
    let fixed = make_all_consts(&[core, &formatted]);
    assert!(
        fixed.contains("const OFFSET = vect(1.0, -2.0, 3.0);"),
        "{fixed}"
    );
    assert!(fixed.contains("const USE_FLASH = true;"), "{fixed}");
    assert!(fixed.contains("const AIM = rot(0, 100, 0);"), "{fixed}");
    assert_eq!(
        usagi_core::format::format_text(&fixed, &options).unwrap(),
        fixed
    );
}
