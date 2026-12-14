// Tests for the symbol table: declarations, scopes and resolved references.
use usagi_core::ast::{Identifier, PodType};
use usagi_core::symbols::{
    Access, ConstValue, MemberOf, Namespace, Operand, ScopeId, ScopeKind, SymbolId, TypeRef,
};
use usagi_core::{ReferenceKind, SymbolKind, SymbolTable, parse_program};

fn table(source: &str) -> SymbolTable {
    parse_program(source)
        .unwrap_or_else(|e| panic!("{}\n{:?}", source, e))
        .symbols
}

fn id(name: &str) -> Identifier {
    Identifier::new(name)
}

#[track_caller]
fn find(table: &SymbolTable, scope: ScopeId, ns: Namespace, name: &str) -> SymbolId {
    table
        .lookup(scope, ns, &id(name))
        .unwrap_or_else(|| panic!("{} not found", name))
}

/// The scope of the function or state named `name` at its first occurrence
/// after `after` in `source`.
#[track_caller]
fn scope_named(table: &SymbolTable, source: &str, after: &str, name: &str) -> ScopeId {
    let start = source.find(after).unwrap() + after.len();
    let offset = start + source[start..].find(name).unwrap();
    table.scope_of(offset).expect("no scope")
}

/// The kinds of the references to `symbol`, with the text at each.
fn references(table: &SymbolTable, source: &str, symbol: SymbolId) -> Vec<(ReferenceKind, String)> {
    table
        .references_to(symbol)
        .map(|r| (r.kind, source[r.span.start..r.span.end].to_string()))
        .collect()
}

const DECLARATIONS: &str = "class Foo extends Bar;\n\
    const N = 2;\n\
    var int A[N];\n\
    var private byte B;\n\
    enum EColor\n{\n    C_Red,\n    C_Green\n};\n\
    struct SPoint\n{\n    var int X, Y;\n};\n\
    function F(int Arg)\n{\n    local int L;\n    L = Arg;\n}\n\
    state S\n{\n    const K = 1;\n    function F(int Arg2) {}\nBegin:\n    Stop;\n}\n";

#[test]
fn class_info() {
    let t = table(DECLARATIONS);
    let class = t.class().unwrap();
    assert_eq!(class.name, id("Foo"));
    assert_eq!(class.parent, Some(id("Bar")));
    assert!(!class.is_native);
    assert_eq!(class.span.line, Some(1));
}

#[test]
fn class_members() {
    let t = table(DECLARATIONS);
    let n = t.symbol(find(&t, ScopeId::CLASS, Namespace::Value, "N"));
    assert_eq!(
        n.kind,
        SymbolKind::Const {
            value: ConstValue::Integer(2)
        }
    );

    // Lookup is case-insensitive; the symbol keeps the declared case.
    let a = t.symbol(find(&t, ScopeId::CLASS, Namespace::Value, "a"));
    assert_eq!(a.name.string, "A");
    assert_eq!(a.kind.array_size(), Some(2));
    assert_eq!(a.kind.type_(), Some(&TypeRef::Pod(PodType::Int)));
    assert_eq!(a.span.line, Some(3));

    let b = t.symbol(find(&t, ScopeId::CLASS, Namespace::Value, "B"));
    assert_eq!(b.access, Access::Private);
    assert_eq!(b.kind.type_(), Some(&TypeRef::Pod(PodType::Byte)));

    let green = t.symbol(find(&t, ScopeId::CLASS, Namespace::Value, "C_Green"));
    let color = find(&t, ScopeId::CLASS, Namespace::Type, "EColor");
    assert_eq!(
        green.kind,
        SymbolKind::EnumValue {
            enum_: color,
            index: 1
        }
    );

    // Namespaces are separate.
    assert!(
        t.lookup(ScopeId::CLASS, Namespace::Value, &id("F"))
            .is_none()
    );
    assert!(
        t.lookup(ScopeId::CLASS, Namespace::Function, &id("F"))
            .is_some()
    );
}

#[test]
fn struct_scope() {
    let t = table(DECLARATIONS);
    let point = find(&t, ScopeId::CLASS, Namespace::Type, "SPoint");
    let (scope, _) = t
        .scopes()
        .find(|(_, s)| s.kind == ScopeKind::Struct(point))
        .unwrap();
    let names: Vec<_> = t
        .scope(scope)
        .symbols()
        .iter()
        .map(|&s| t.symbol(s).name.string.clone())
        .collect();
    assert_eq!(names, vec!["X", "Y"]);
    // Members aren't class members.
    assert!(
        t.lookup(ScopeId::CLASS, Namespace::Value, &id("X"))
            .is_none()
    );
}

#[test]
fn function_and_state_scopes() {
    let t = table(DECLARATIONS);
    let f = scope_named(&t, DECLARATIONS, "function ", "F");
    assert!(matches!(
        t.symbol(find(&t, f, Namespace::Value, "Arg")).kind,
        SymbolKind::Argument { .. }
    ));
    assert!(matches!(
        t.symbol(find(&t, f, Namespace::Value, "L")).kind,
        SymbolKind::Local { .. }
    ));
    // Class members are visible from the function.
    assert_eq!(
        find(&t, f, Namespace::Value, "N"),
        find(&t, ScopeId::CLASS, Namespace::Value, "N")
    );

    let s = scope_named(&t, DECLARATIONS, "state ", "S");
    assert!(matches!(t.scope(s).kind, ScopeKind::State(_)));
    assert!(matches!(
        t.symbol(find(&t, s, Namespace::Label, "Begin")).kind,
        SymbolKind::Label
    ));

    // The state's `F` overrides the class's.
    let state_f = scope_named(&t, DECLARATIONS, "state S", "F");
    assert_eq!(t.scope(state_f).parent, Some(s));
    assert_ne!(
        find(&t, s, Namespace::Function, "F"),
        find(&t, ScopeId::CLASS, Namespace::Function, "F")
    );
    // A state function sees the state's consts and the class's members.
    assert!(matches!(
        t.symbol(find(&t, state_f, Namespace::Value, "K")).kind,
        SymbolKind::Const { .. }
    ));
    assert!(t.lookup(state_f, Namespace::Value, &id("A")).is_some());
    assert!(t.lookup(state_f, Namespace::Value, &id("Arg")).is_none());
}

const RESOLUTION: &str = "class Foo extends Object;\n\
    var int V;\n\
    function F(int V2)\n{\n    local int V;\n    V = 1;\n    Self.V = 2;\n    default.V = 3;\n    G(V2);\n    Inherited = 1;\n    InheritedFunction();\n}\n\
    function G(int A) {}\n";

#[test]
fn locals_hide_class_variables() {
    let t = table(RESOLUTION);
    let f = scope_named(&t, RESOLUTION, "function ", "F");
    let local = find(&t, f, Namespace::Value, "V");
    let member = find(&t, ScopeId::CLASS, Namespace::Value, "V");
    assert_ne!(local, member);
    assert_eq!(
        references(&t, RESOLUTION, local),
        vec![(ReferenceKind::Write, "V".into())]
    );
    // `Self.V` and `default.V` are the class's.
    assert_eq!(
        references(&t, RESOLUTION, member),
        vec![
            (ReferenceKind::Write, "V".into()),
            (ReferenceKind::Write, "V".into())
        ]
    );
    let g = find(&t, ScopeId::CLASS, Namespace::Function, "G");
    assert_eq!(
        references(&t, RESOLUTION, g),
        vec![(ReferenceKind::Call, "G".into())]
    );
    let v2 = find(&t, f, Namespace::Value, "V2");
    assert_eq!(
        references(&t, RESOLUTION, v2),
        vec![(ReferenceKind::Read, "V2".into())]
    );
}

#[test]
fn inherited_names_are_unresolved() {
    let t = table(RESOLUTION);
    for name in ["Inherited", "InheritedFunction"] {
        let offset = RESOLUTION.find(name).unwrap();
        assert!(t.reference_at(offset).is_none(), "{}", name);
    }
    // Every reference points at something declared in the file.
    assert_eq!(t.references().len(), 5);
}

#[test]
fn reference_kinds() {
    let cases = [
        ("L = 1;", ReferenceKind::Write),
        ("L += 1;", ReferenceKind::Write),
        ("L $= \"x\";", ReferenceKind::Write),
        ("L++;", ReferenceKind::Write),
        ("--L;", ReferenceKind::Write),
        ("for (L = 0; true; L++) {}", ReferenceKind::Write),
        ("if (++L > 0) {}", ReferenceKind::Read),
        ("A = L;", ReferenceKind::Read),
        ("F(L);", ReferenceKind::Read),
        ("L.X = 1;", ReferenceKind::Read),
        ("L[0] = 1;", ReferenceKind::Read),
        ("switch (A) { case L: break; }", ReferenceKind::Read),
    ];
    for (body, kind) in cases {
        let source = format!(
            "class Foo extends Object;\nfunction F(int A)\n{{\n    local int L;\n    {}\n}}\n",
            body
        );
        let t = table(&source);
        let f = scope_named(&t, &source, "function ", "F");
        let l = find(&t, f, Namespace::Value, "L");
        let kinds: Vec<_> = t.references_to(l).map(|r| r.kind).collect();
        assert!(
            !kinds.is_empty() && kinds.iter().all(|&k| k == kind),
            "{}: {:?}",
            body,
            kinds
        );
    }
}

#[test]
fn state_resolution() {
    let source = "class Foo extends Object;\n\
        function F() {}\n\
        state S\n{\n    function F() {}\n    function G() { F(); global.F(); Self.F(); }\nBegin:\n    F();\n    goto 'Begin';\n}\n\
        state T extends S\n{\n    ignores F;\n}\n";
    let t = table(source);
    let class_f = find(&t, ScopeId::CLASS, Namespace::Function, "F");
    let s = scope_named(&t, source, "state ", "S");
    let state_f = find(&t, s, Namespace::Function, "F");
    // `global.F()` and `ignores F` name the class's version.
    assert_eq!(
        references(&t, source, class_f),
        vec![
            (ReferenceKind::Call, "F".into()),
            (ReferenceKind::Name, "F".into())
        ]
    );
    // The rest resolve to the state's.
    assert_eq!(t.references_to(state_f).count(), 3);
    let begin = find(&t, s, Namespace::Label, "Begin");
    assert_eq!(
        references(&t, source, begin),
        vec![(ReferenceKind::Name, "Begin".into())]
    );
    let state_s = find(&t, ScopeId::CLASS, Namespace::State, "S");
    assert_eq!(
        references(&t, source, state_s),
        vec![(ReferenceKind::Name, "S".into())]
    );
}

#[test]
fn replication_and_defaultproperties() {
    let source = "class Foo extends Actor;\nvar int V;\nfunction ServerF();\n\
        replication\n{\n    reliable if (Role < ROLE_Authority)\n        ServerF;\n    reliable if (bNetInitial)\n        V;\n}\n\
        defaultproperties\n{\n    v=1\n    Inherited=2\n}\n";
    let t = table(source);
    let v = find(&t, ScopeId::CLASS, Namespace::Value, "V");
    assert_eq!(
        references(&t, source, v),
        vec![
            (ReferenceKind::Replication, "V".into()),
            (ReferenceKind::DefaultProperty, "v".into())
        ]
    );
    let server_f = find(&t, ScopeId::CLASS, Namespace::Function, "ServerF");
    assert_eq!(
        references(&t, source, server_f),
        vec![(ReferenceKind::Replication, "ServerF".into())]
    );
    // The reference keeps the case it was written in.
    let r = t.references_to(v).last().unwrap();
    assert_eq!(r.text, "v");
    assert_eq!(r.span.line, Some(13));
}

#[test]
fn symbol_and_reference_at_offsets() {
    let t = table(RESOLUTION);
    let declaration = RESOLUTION.find("var int V").unwrap() + "var int ".len();
    let member = find(&t, ScopeId::CLASS, Namespace::Value, "V");
    assert_eq!(t.symbol_at(declaration), Some(member));
    assert_eq!(t.symbol_at(declaration + 1), None);

    let call = RESOLUTION.find("G(V2)").unwrap();
    let r = t.reference_at(call).unwrap();
    assert_eq!(r.symbol, find(&t, ScopeId::CLASS, Namespace::Function, "G"));
    assert!(t.reference_at(call + 1).is_none());
    let argument = t.reference_at(call + 3).unwrap();
    assert_eq!(argument.text, "V2");
}

#[test]
fn native_classes() {
    let t = table("class Foo extends Object\n    native;\n");
    assert!(t.class().unwrap().is_native);
}

#[test]
fn labels_and_state_transitions() {
    let source = "class Foo extends Actor;\nvar name N;\n\
        state S\n{\n    function F() { GotoState( , 'Inner'); }\nBegin:\n    if (bHidden) { Inner: Stop; }\n}\n\
        state T\n{\nInner:\n    Stop;\n}\n\
        function G() { GotoState('S', 'Begin'); GotoState(N, 'Inner'); Goto('Begin'); }\n";
    let t = table(source);
    let s = scope_named(&t, source, "state ", "S");
    let inner = find(&t, s, Namespace::Label, "Inner");
    // From `GotoState( , 'Inner')` in S, and `GotoState(N, 'Inner')`.
    assert_eq!(t.references_to(inner).count(), 2);
    let state_t = scope_named(&t, source, "state ", "T");
    let t_inner = find(&t, state_t, Namespace::Label, "Inner");
    assert_eq!(t.references_to(t_inner).count(), 1);
    let begin = find(&t, s, Namespace::Label, "Begin");
    assert_eq!(t.references_to(begin).count(), 1);
    let state_s = find(&t, ScopeId::CLASS, Namespace::State, "S");
    assert_eq!(
        references(&t, source, state_s),
        vec![(ReferenceKind::Name, "S".into())]
    );
    match &t.symbol(state_s).kind {
        SymbolKind::State { extends } => assert!(extends.is_none()),
        other => panic!("{:?}", other),
    }
}

#[test]
fn the_state_a_state_extends() {
    let t = table("class A extends B;\nvar int V;\nstate S {}\nstate T extends S {}\n");
    let extends = |ns, name| t.symbol(find(&t, ScopeId::CLASS, ns, name)).kind.extends();
    assert_eq!(extends(Namespace::State, "S"), None);
    assert_eq!(extends(Namespace::State, "T"), Some(&id("S")));
    assert_eq!(extends(Namespace::Value, "V"), None);
}

#[test]
fn unresolved_uses_in_bodies() {
    let source = "class A extends B;\n\
        var int Mine;\n\
        function F(int Arg) {\n\
            local int L;\n\
            Mine = L + Arg + Inherited;\n\
            Self.Other = 1;\n\
            Helper();\n\
            Global.Up();\n\
            Default.Base = 2;\n\
            Static.Util();\n\
            Label: Goto('Label');\n\
        }\n\
        state S { Begin: Goto('Begin'); }\n";
    let t = table(source);
    let uses: Vec<(String, ReferenceKind, bool)> = t
        .unresolved_uses()
        .iter()
        .map(|u| (u.name.as_str().to_string(), u.kind, u.instance))
        .collect();
    assert_eq!(
        uses,
        vec![
            ("Inherited".to_string(), ReferenceKind::Read, true),
            ("Other".to_string(), ReferenceKind::Write, true),
            ("Helper".to_string(), ReferenceKind::Call, true),
            ("Up".to_string(), ReferenceKind::Call, true),
            ("Base".to_string(), ReferenceKind::Write, false),
            ("Util".to_string(), ReferenceKind::Call, false),
            ("Goto".to_string(), ReferenceKind::Call, true),
            ("Goto".to_string(), ReferenceKind::Call, true),
        ]
    );
    let f = scope_named(&t, source, "function ", "F");
    assert!(t.unresolved_uses()[..6].iter().all(|u| u.scope == f));
}

/// Each member use: what it's of, how it's used, the text of its name and
/// its line.
fn member_uses(source: &str) -> Vec<(MemberOf, ReferenceKind, String, Option<usize>)> {
    let mut program = parse_program(source).unwrap_or_else(|e| panic!("{}\n{:?}", source, e));
    let lines = usagi_core::LineIndex::new(source);
    program.symbols.set_lines(|offset| lines.line(offset));
    program
        .symbols
        .member_uses()
        .iter()
        .map(|m| {
            assert_eq!(m.name.as_str(), &source[m.span.start..m.span.end]);
            (
                m.of.clone(),
                m.kind,
                m.name.as_str().to_string(),
                m.span.line,
            )
        })
        .collect()
}

#[test]
fn member_uses_of_other_objects() {
    let source = "class Foo extends Bar;\n\
        var Actor A;\n\
        function F()\n{\n\
        A.Destroy();\n\
        A.Owner.Tag = 'X';\n\
        A.Tick(A.LifeSpan);\n\
        }\n";
    let name = |n: &str| Operand::Name(id(n));
    let member = |base: &str, n: &str| Operand::Member(Box::new(name(base)), id(n));
    assert_eq!(
        member_uses(source),
        vec![
            (
                MemberOf::Object(name("A")),
                ReferenceKind::Call,
                "Destroy".into(),
                Some(5)
            ),
            (
                MemberOf::Object(member("A", "Owner")),
                ReferenceKind::Write,
                "Tag".into(),
                Some(6)
            ),
            (
                MemberOf::Object(name("A")),
                ReferenceKind::Read,
                "Owner".into(),
                Some(6)
            ),
            (
                MemberOf::Object(name("A")),
                ReferenceKind::Call,
                "Tick".into(),
                Some(7)
            ),
            (
                MemberOf::Object(name("A")),
                ReferenceKind::Read,
                "LifeSpan".into(),
                Some(7)
            ),
        ]
    );
    // The object is still a reference to `A`.
    let t = table(source);
    let a = find(&t, ScopeId::CLASS, Namespace::Value, "A");
    assert_eq!(t.references_to(a).count(), 4);
}

#[test]
fn member_uses_through_static_default_and_super() {
    let source = "class Foo extends Bar;\n\
        var class<Actor> C;\n\
        function F()\n{\n\
        C.static.G();\n\
        class'Baz'.static.H();\n\
        C.default.D = 1;\n\
        I = C.default.D + C.static.J;\n\
        Super.K();\n\
        super(Actor).L();\n\
        Super(C).M();\n\
        Super(Actor, C).N();\n\
        Super(C[0]).O();\n\
        }\n";
    let c = || Operand::Name(id("C"));
    let uses: Vec<_> = member_uses(source)
        .into_iter()
        .map(|(of, kind, name, _)| (of, kind, name))
        .collect();
    assert_eq!(
        uses,
        vec![
            (MemberOf::Static(c()), ReferenceKind::Call, "G".into()),
            (
                MemberOf::Static(Operand::Cast(TypeRef::Class(id("Baz")))),
                ReferenceKind::Call,
                "H".into()
            ),
            (MemberOf::Default(c()), ReferenceKind::Write, "D".into()),
            (MemberOf::Default(c()), ReferenceKind::Read, "D".into()),
            (MemberOf::Static(c()), ReferenceKind::Read, "J".into()),
            (MemberOf::Super(None), ReferenceKind::Call, "K".into()),
            (
                MemberOf::Super(Some(id("Actor"))),
                ReferenceKind::Call,
                "L".into()
            ),
            (
                MemberOf::Super(Some(id("C"))),
                ReferenceKind::Call,
                "M".into()
            ),
            (
                MemberOf::Object(Operand::Call(
                    Box::new(Operand::Super(None)),
                    vec![Operand::Name(id("Actor")), Operand::Name(id("C"))],
                )),
                ReferenceKind::Call,
                "N".into()
            ),
            (
                MemberOf::Object(Operand::Call(
                    Box::new(Operand::Super(None)),
                    vec![Operand::Index(Box::new(Operand::Name(id("C"))))],
                )),
                ReferenceKind::Call,
                "O".into()
            ),
        ]
    );
}

#[test]
fn members_of_self_are_not_member_uses() {
    let source = "class Foo extends Bar;\n\
        var int V;\n\
        function F()\n{\n\
        Self.G();\n\
        Self.V = Self.V + default.V + Self.default.V;\n\
        static.G();\n\
        G();\n\
        }\n\
        function G();\n";
    assert!(member_uses(source).is_empty());
}

#[test]
fn assignments_in_object_blocks_are_the_objects_not_the_classes() {
    let table = table(
        "class C extends Object;\nvar int X;\ndefaultproperties\n{\n    X=1\n    \
         Begin Object Class=Foo Name=Sub\n        Y=2\n        \
         Begin Object Class=Bar Name=Inner\n            Z=3\n        End Object\n    \
         End Object\n}\n",
    );
    let names: Vec<&str> = table.object_defaults().iter().map(|n| n.as_str()).collect();
    assert_eq!(names, ["Y", "Z"]);
}

#[test]
fn names_assigned_inside_default_values() {
    use usagi_core::symbols::DefaultStep;
    let source = "class Foo extends Actor;
defaultproperties
{
    Wound=(Depth=3, Inner=(Deep=1))
    Wounds(1)=(Depth=2)
    List=((Depth=1),(Depth=2))
    Begin Object Class=Pawn Name=P
        Health=4
        Wound=(Depth=1)
    End Object
}
";
    let table = table(source);
    let seen: Vec<_> = table
        .default_members()
        .iter()
        .map(|m| {
            let path: Vec<String> = m
                .path
                .iter()
                .map(|step| match step {
                    DefaultStep::Member(name) => name.as_str().to_string(),
                    DefaultStep::Index => "[]".into(),
                })
                .collect();
            let class = m.class.as_ref().map_or("", |c| c.as_str());
            assert_eq!(&source[m.span.start..m.span.end], m.name.as_str());
            format!("{class}:{}:{}", path.join("."), m.name.as_str())
        })
        .collect();
    assert_eq!(
        seen,
        vec![
            "Pawn::Health",
            "Pawn::Wound",
            "Pawn:Wound:Depth",
            ":Wound:Depth",
            ":Wound:Inner",
            ":Wound.Inner:Deep",
            ":Wounds.[]:Depth",
            ":List.[]:Depth",
            ":List.[]:Depth",
        ]
    );
    let member = &table.default_members()[5];
    assert_eq!(
        member.operand(2),
        Some(Operand::Member(
            Box::new(Operand::Name(id("Wound"))),
            id("Inner")
        ))
    );
    assert_eq!(table.default_members()[0].operand(0), None);
}

#[test]
fn names_written_in_declarations_and_literals() {
    use usagi_core::symbols::NameRole;
    let source = "class Foo extends Bar.Baz within Qux dependson(Quux);
struct S extends T { var U.V Member; };
var array<Pawn> Many;
var class<Actor> Kind;
function Ret F(Arg A)
{
    local Loc L;
    L = Cast(class<Meta>(A));
    L = class'Pkg.Named';
    L = Texture'Pkg.Group.Tex';
}
state Run extends Walk
{
    ignores Hurt;
}
defaultproperties
{
    Kind=class'Pkg.Other'
    Skin=Texture'Pkg.Skin'
    Wounds=((Mat=Material'M.N'))
    Begin Object Class=Pkg.Obj Name=O
    End Object
}
";
    let table = table(source);
    let seen: Vec<String> = table
        .written_names()
        .iter()
        .map(|w| format!("{:?} {}", w.role, w.name.as_str()))
        .collect();
    assert_eq!(
        seen,
        [
            "Parent Bar.Baz",
            "Within Qux",
            "DependsOn Quux",
            "StructParent T",
            "Type U.V",
            "Type Pawn",
            "ClassLimit Actor",
            "Type Ret",
            "Type Arg",
            "Type Loc",
            "StateParent Walk",
            "Ignores Hurt",
            "ClassLimit Meta",
            "ObjectClass class",
            "ClassPath Pkg.Named",
            "ObjectClass Texture",
            "ObjectClass class",
            "ClassPath Pkg.Other",
            "ObjectClass Texture",
            "ObjectClass Material",
            "ObjectClass Pkg.Obj",
        ]
    );
    // Every name is at its span, and its parts are cut at the dots.
    for written in table.written_names() {
        let at = &source[written.span.start..written.span.end];
        if written.role != NameRole::ObjectClass || at.eq_ignore_ascii_case(written.name.as_str()) {
            assert_eq!(at, written.name.as_str(), "{written:?}");
        }
        let parts: Vec<&str> = written.parts().iter().map(|(p, _)| *p).collect();
        assert_eq!(parts.join("."), written.name.as_str());
        for (part, span) in written.parts() {
            assert_eq!(&source[span.start..span.end], part);
        }
    }
}

#[test]
fn array_count_size() {
    let t = table(
        "class Foo extends Object;\nvar name Tags[8];\nvar int Floors[ArrayCount(Tags)];\nvar int One;\nvar int Bad[ArrayCount(One)];\n",
    );
    let floors = t.symbol(find(&t, ScopeId::CLASS, Namespace::Value, "Floors"));
    assert_eq!(floors.kind.array_size(), Some(8));
    // `ArrayCount` reads the array it names.
    let tags = find(&t, ScopeId::CLASS, Namespace::Value, "Tags");
    assert!(t.references_to(tags).count() > 0);
    let bad = t.symbol(find(&t, ScopeId::CLASS, Namespace::Value, "Bad"));
    assert_eq!(bad.kind.array_size(), None);
}

const TRIMMED: &str = "class Foo extends Actor;
var int Count;
function F(int A)
{
    local Actor Other;
    Count = A + 1;
    G(Other);
    switch (A) { case 1: break; }
}
function G(Actor B);
defaultproperties
{
    Count=2
    Thing=(X=1)
}
";

#[test]
fn a_trimmed_table_keeps_its_declarations_and_uses() {
    let full = table(TRIMMED);
    assert!(!full.is_trimmed());
    assert!(!full.calls().is_empty() && !full.typed_values().is_empty());
    let mut trimmed = full.clone();
    trimmed.trim();
    assert!(trimmed.is_trimmed());
    // What other classes are checked with stays.
    assert_eq!(
        trimmed.class().map(|c| &c.name),
        full.class().map(|c| &c.name)
    );
    assert_eq!(trimmed.iter().count(), full.iter().count());
    assert_eq!(trimmed.references().len(), full.references().len());
    assert_eq!(
        trimmed.unresolved_uses().len(),
        full.unresolved_uses().len()
    );
    assert_eq!(trimmed.default_properties(), full.default_properties());
}

#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "calls of a trimmed table")]
fn reading_what_was_trimmed_is_a_mistake() {
    let mut trimmed = table(TRIMMED);
    trimmed.trim();
    let _ = trimmed.calls();
}

#[test]
fn declaration_spans_of_types_variables_and_states() {
    let source = "class Foo extends Actor;\n\
                  var int A, B;\n\
                  enum EKind { K_One };\n\
                  struct S { var float X; };\n\
                  state Idle { function G() {} }\n\
                  function F(int Arg) { local int L; }\n";
    let table = table(source);
    let text = |scope, ns, name| {
        let span = table.declaration_span(find(&table, scope, ns, name));
        span.map(|s| &source[s.start..s.end])
    };
    let class = ScopeId::CLASS;
    assert_eq!(text(class, Namespace::Value, "A"), Some("var int A, B;"));
    assert_eq!(text(class, Namespace::Value, "B"), Some("var int A, B;"));
    assert_eq!(
        text(class, Namespace::Type, "EKind"),
        Some("enum EKind { K_One }")
    );
    assert_eq!(text(class, Namespace::Value, "K_One"), None);
    assert_eq!(
        text(class, Namespace::Type, "S"),
        Some("struct S { var float X; }")
    );
    let struct_ = find(&table, class, Namespace::Type, "S");
    let (s, _) = (table.scopes())
        .find(|(_, scope)| scope.kind == ScopeKind::Struct(struct_))
        .unwrap();
    assert_eq!(text(s, Namespace::Value, "X"), Some("var float X;"));
    assert_eq!(
        text(class, Namespace::State, "Idle"),
        Some("state Idle { function G() {} }")
    );
    let f = scope_named(&table, source, "function ", "F");
    assert_eq!(text(f, Namespace::Value, "Arg"), None);
    assert_eq!(text(f, Namespace::Value, "L"), None);
}
