//! Importing text as the engine imports it.

use std::sync::Arc;

use usagi_runtime::import::{
    Applied, Assignment, DefaultProperties, Found, Resolve, atof, atoi, find_property, import,
    import_properties, parse_token, read_token,
};
use usagi_runtime::{Enum, Layout, ObjectPath, Property, Type, Value, Values};

/// Finds objects whose path starts with `Pkg.`, says objects in `Gone.`
/// don't exist, and doesn't know the rest. Delegates: `Menu`'s functions
/// `Go` and `Stop` exist.
struct World;

impl Resolve for World {
    fn object(&self, class: Option<&str>, path: &str) -> Found<ObjectPath> {
        if path.starts_with("Pkg.") {
            Found::Is(ObjectPath::new(class.unwrap_or("Object"), path))
        } else if path.starts_with("Gone.") {
            Found::Missing
        } else {
            Found::Unknown
        }
    }

    fn delegate(&self, object: &str, function: &str) -> Found<(ObjectPath, String)> {
        match (object, function.to_ascii_lowercase().as_str()) {
            ("Menu", "go") => Found::Is((ObjectPath::new("Class", "Pkg.Menu"), "Go".to_string())),
            ("Menu", _) => Found::Missing,
            _ => Found::Unknown,
        }
    }
}

fn prop(name: &str, ty: Type) -> Property {
    Property::new(name, 1, 0, ty)
}

fn mode() -> Type {
    Type::Byte(Some(Arc::new(Enum {
        name: "EMode".to_string(),
        values: vec!["MODE_Off".to_string(), "MODE_On".to_string()],
    })))
}

fn point() -> Arc<Layout> {
    let mut codes = prop("Code", Type::Int);
    codes.array_dim = 2;
    let mut native = prop("Native", Type::Int);
    native.flags = usagi_runtime::CPF_NATIVE;
    Arc::new(Layout::new(
        "Point",
        vec![prop("X", Type::Int), prop("Y", Type::Float), codes, native],
    ))
}

/// Imports `text` into the zero of `ty` (or `start`): the value, and what
/// was left of the text (`None` for a failure).
fn imported(ty: &Type, text: &str) -> (Value, Option<String>) {
    imported_into(ty, text, Value::zero(ty))
}

fn imported_into(ty: &Type, text: &str, start: Value) -> (Value, Option<String>) {
    let mut value = start;
    let rest = import(ty, text, &mut value, &World).map(str::to_string);
    (value, rest)
}

#[test]
fn numbers_as_the_c_library_reads_them() {
    assert_eq!(atoi("42abc"), 42);
    assert_eq!(atoi("  -7"), -7);
    assert_eq!(atoi("+3"), 3);
    assert_eq!(atoi("x"), 0);
    assert_eq!(atoi("99999999999"), i32::MAX);
    assert_eq!(atoi("-99999999999"), i32::MIN);
    assert_eq!(atof("1.5"), 1.5);
    assert_eq!(atof(" -.5e1x"), -5.0);
    assert_eq!(atof("1.f"), 1.0);
    assert_eq!(atof("+2E+2"), 200.0);
    assert_eq!(atof("3e"), 3.0);
    assert_eq!(atof("."), 0.0);
    assert_eq!(atof("abc"), 0.0);
}

#[test]
fn tokens() {
    assert_eq!(
        read_token("Foo_1-2.b,", false),
        Some(("Foo_1-2".to_string(), ".b,"))
    );
    assert_eq!(
        read_token("Pkg.Name'", true),
        Some(("Pkg.Name".to_string(), "'"))
    );
    assert_eq!(
        read_token("\"a\\\\b\\41\"rest", false),
        Some(("a\\bA".to_string(), "rest"))
    );
    // A hex escape at the end, with missing digits.
    assert_eq!(read_token("\"x\\", false), None);
    assert_eq!(read_token("\"open", false), None);
    assert_eq!(read_token("\"broken\nline\"", false), None);
    // Anything else is one character, left where it is.
    assert_eq!(read_token("'x'", false), Some(("'".to_string(), "'x'")));
    assert_eq!(read_token("", false), Some((String::new(), "")));
    assert_eq!(parse_token("  \"a \\\"b\" c"), ("a \"b".to_string(), " c"));
    assert_eq!(parse_token("\"open"), ("open".to_string(), ""));
    assert_eq!(parse_token("\"end\\"), ("end".to_string(), ""));
    assert_eq!(parse_token("word next"), ("word".to_string(), " next"));
}

#[test]
fn simple_values() {
    assert_eq!(
        imported(&Type::Int, "12,"),
        (Value::Int(12), Some(",".into()))
    );
    assert_eq!(
        imported(&Type::Int, "1.5"),
        (Value::Int(1), Some(".5".into()))
    );
    // Not a number: unchanged.
    assert_eq!(
        imported_into(&Type::Int, "x", Value::Int(4)),
        (Value::Int(4), Some("x".into()))
    );
    assert_eq!(
        imported(&Type::Pointer, "-3"),
        (Value::Int(-3), Some(String::new()))
    );
    assert_eq!(
        imported(&Type::Float, "1.5)"),
        (Value::Float(1.5), Some(")".into()))
    );
    assert_eq!(
        imported(&Type::Float, "2"),
        (Value::Float(2.0), Some(String::new()))
    );
    for (text, value) in [("True", true), ("1", true), ("false", false), ("0", false)] {
        assert_eq!(imported(&Type::Bool, text).0, Value::Bool(value));
    }
    assert_eq!(
        imported_into(&Type::Bool, "yes", Value::Bool(true)),
        (Value::Bool(true), None)
    );
    assert_eq!(imported(&Type::Bool, "\"open").1, None);
    assert_eq!(
        imported(&Type::Name, "Foo.Bar").0,
        Value::Name("Foo".into())
    );
    assert_eq!(imported(&Type::Name, "\"\"").0, Value::Name("None".into()));
    assert_eq!(imported(&Type::Name, "\"open").1, None);
    assert_eq!(
        imported(&Type::Str, "\"Hi there\",").0,
        Value::Str("Hi there".into())
    );
    assert_eq!(
        imported(&Type::Map, "anything"),
        (Value::Unknown, Some("anything".into()))
    );
}

#[test]
fn bytes_and_enums() {
    assert_eq!(imported(&Type::Byte(None), "300").0, Value::Byte(44));
    assert_eq!(imported(&Type::Byte(None), "x"), (Value::Byte(0), None));
    assert_eq!(imported(&mode(), "mode_on,").0, Value::Byte(1));
    // A number after the enum's name is read; a number alone isn't, as the
    // engine reads the number as a name first.
    assert_eq!(
        imported_into(&mode(), "2", Value::Byte(1)),
        (Value::Byte(1), None)
    );
    assert_eq!(imported(&mode(), "\"open").1, None);
    assert_eq!(imported(&mode(), "-1"), (Value::Byte(0), None));
}

#[test]
fn objects() {
    let object = |class: &str, path: &str| Value::Object(Some(ObjectPath::new(class, path)));
    assert_eq!(imported(&Type::OBJECT, "None").0, Value::Object(None));
    assert_eq!(
        imported(&Type::OBJECT, "Texture'Pkg.Brick',").0,
        object("Texture", "Pkg.Brick")
    );
    assert_eq!(
        imported(&Type::OBJECT, "Texture 'Pkg.Brick'").0,
        object("Texture", "Pkg.Brick")
    );
    assert_eq!(
        imported(&Type::OBJECT, "Pkg.Brick").0,
        object("Object", "Pkg.Brick")
    );
    // Not found: none, and a failure.
    assert_eq!(
        imported(&Type::OBJECT, "Texture'Gone.X'"),
        (Value::Object(None), None)
    );
    // Not known.
    assert_eq!(
        imported(&Type::OBJECT, "Brick"),
        (Value::Unknown, Some(String::new()))
    );
    // Malformed.
    assert_eq!(imported(&Type::OBJECT, "\"open").1, None);
    assert_eq!(imported(&Type::OBJECT, "Texture'\"open").1, None);
    assert_eq!(imported(&Type::OBJECT, "Texture'Pkg.Brick").1, None);
}

#[test]
fn delegates() {
    let go = Value::Delegate {
        object: Some(ObjectPath::new("Class", "Pkg.Menu")),
        function: "Go".to_string(),
    };
    assert_eq!(
        imported(&Type::Delegate, "Menu.go"),
        (go, Some(String::new()))
    );
    assert_eq!(
        imported(&Type::Delegate, "Menu.Nope").0,
        Value::zero(&Type::Delegate)
    );
    assert_eq!(imported(&Type::Delegate, "Other").0, Value::Unknown);
}

#[test]
fn arrays_are_replaced() {
    let ty = Type::Array(Box::new(Type::Int));
    let ints = |values: &[i32]| Value::Array(values.iter().map(|&v| Value::Int(v)).collect());
    let start = ints(&[9, 9, 9, 9]);
    assert_eq!(
        imported_into(&ty, "(1,2)", start.clone()),
        (ints(&[1, 2]), Some(String::new()))
    );
    assert_eq!(imported_into(&ty, "()", start.clone()).0, ints(&[]));
    // Empty elements are zero.
    assert_eq!(imported(&ty, "(1,,3)").0, ints(&[1, 0, 3]));
    assert_eq!(imported(&ty, "(,,)").0, ints(&[0, 0]));
    assert_eq!(imported(&ty, "(,2)").0, ints(&[0, 2]));
    // Not an array: unchanged; cut short: what was read.
    assert_eq!(imported_into(&ty, "1", start.clone()), (start, None));
    assert_eq!(imported(&ty, "(1,2"), (ints(&[1, 2]), None));
    assert_eq!(imported(&ty, "(1,"), (ints(&[1, 0]), None));
    // An element that fails.
    let names = Type::Array(Box::new(Type::Bool));
    assert_eq!(imported(&names, "(True,maybe)").1, None);
    assert_eq!(imported(&ty, "(1 2)").1, None);
}

#[test]
fn structs_change_what_they_name() {
    let ty = Type::Struct(point());
    let slots = |x: i32, y: f32, c0: i32, c1: i32| {
        Value::Struct(vec![
            Value::Int(x),
            Value::Float(y),
            Value::Int(c0),
            Value::Int(c1),
            Value::Int(0),
        ])
    };
    let start = slots(1, 2.0, 3, 4);
    assert_eq!(
        imported_into(&ty, "(Y=5,Code[1]=7),", start.clone()),
        (slots(1, 5.0, 3, 7), Some(",".into()))
    );
    assert_eq!(imported_into(&ty, "()", start.clone()).0, start);
    // A member with no value is left as it is.
    assert_eq!(
        imported_into(&ty, "(X=,Y=6)", start.clone()).0,
        slots(1, 6.0, 3, 4)
    );
    // Members it doesn't have (or doesn't export) are skipped, past their
    // parentheses; a space makes a name it doesn't have.
    assert_eq!(
        imported_into(&ty, "(Z=(1,(2)),Native=5, X=8,X=9)", start.clone()).0,
        slots(9, 2.0, 3, 4)
    );
    // Malformed: what was read before stays.
    assert_eq!(
        imported_into(&ty, "(X=8,Code[2]=1)", start.clone()),
        (slots(8, 2.0, 3, 4), None)
    );
    assert_eq!(
        imported_into(&ty, "(X=8", start.clone()),
        (slots(8, 2.0, 3, 4), None)
    );
    assert_eq!(imported_into(&ty, "(X=8;", start.clone()).1, None);
    assert_eq!(imported_into(&ty, "(Code[1x]=1)", start.clone()).1, None);
    assert_eq!(imported_into(&ty, "(X8)", start.clone()).1, None);
    assert_eq!(imported_into(&ty, "(Z=(1)", start.clone()).1, None);
    assert_eq!(imported_into(&ty, "(Z=(1", start.clone()).1, None);
    assert_eq!(
        imported_into(&ty, "(X=8,Y=true)", start.clone()).0,
        slots(8, 0.0, 3, 4)
    );
    assert_eq!(
        imported_into(&ty, "X=1", start.clone()),
        (start.clone(), None)
    );
    assert_eq!(
        imported_into(&ty, "(Code[0]=x)", start.clone()),
        (start.clone(), None)
    );
    // A member whose value fails fails the struct.
    let flagged = Type::Struct(Arc::new(Layout::new("F", vec![prop("B", Type::Bool)])));
    assert_eq!(imported(&flagged, "(B=maybe)").1, None);
    // A struct whose value is unknown stays so.
    assert_eq!(
        imported_into(&ty, "(X=1)", Value::Unknown),
        (Value::Unknown, Some(String::new()))
    );
}

#[test]
fn unknown_types() {
    assert_eq!(
        imported(&Type::Unknown, "(1,2),X"),
        (Value::Unknown, Some(",X".into()))
    );
    assert_eq!(imported(&Type::Unknown, "(1"), (Value::Unknown, None));
}

#[test]
fn lines_of_defaultproperties() {
    let text = "\
    A=1
\tB(2) = \"two\" ;
  C[3]=x // a comment
D=\"a // b\"|E=5
/* gone */F=6
G=/*inline*/7
H=8 /* runs
over */ I=9
//****** not a block comment
J(1=bad
K   no equals
L(1) no equals
N=\"a//b\" // and a comment
Begin Object Class=Thing Name=Sub
    L=10
    Begin Object Class=Inner
    End Object
End Object
M=11
";
    let parsed = DefaultProperties::parse(text);
    let names: Vec<(&str, Option<i32>, &str)> = parsed
        .assignments
        .iter()
        .map(|a| (a.name.as_str(), a.index, a.value.as_str()))
        .collect();
    assert_eq!(
        names,
        [
            ("A", None, "1"),
            ("B", Some(2), "\"two\""),
            ("C", Some(3), "x"),
            ("D", None, "\"a // b\""),
            ("E", None, "5"),
            ("F", None, "6"),
            ("G", None, "7"),
            ("H", None, "8"),
            ("I", None, "9"),
            ("N", None, "\"a//b\""),
            ("M", None, "11"),
        ]
    );
    let subobjects: Vec<_> = parsed
        .subobjects
        .iter()
        .map(|s| (s.class.clone(), s.name.clone()))
        .collect();
    assert_eq!(
        subobjects,
        [
            (Some("Thing".to_string()), Some("Sub".to_string())),
            (Some("Inner".to_string()), None),
        ]
    );
    assert_eq!(parsed.subobjects[0].assignments.len(), 1);
    assert_eq!(parsed.subobjects[0].assignments[0].value, "10");
    // Spans are in the text: the line from its first character.
    let a = &parsed.assignments[0];
    assert_eq!(&text[a.span.clone()], "A=1");
    let e = &parsed.assignments[4];
    assert_eq!(&text[e.span.start..e.span.start + 3], "E=5");
    // A line that starts with `}` ends the block, and so does `End
    // DefaultProperties`.
    let parsed = DefaultProperties::parse("A=1\n} B=2\nC=3");
    assert_eq!(parsed.assignments.len(), 1);
    let parsed = DefaultProperties::parse("A=1\nEnd DefaultProperties\nC=3");
    assert_eq!(parsed.assignments.len(), 1);
    let parsed = DefaultProperties::parse("A=1\nEnd Actor\nC=3");
    assert_eq!(parsed.assignments.len(), 1);
    // `Begin` and `End` need to be whole words.
    let parsed = DefaultProperties::parse("Beginning=1\nEndless=2\nBegin Objects=3");
    assert_eq!(parsed.assignments.len(), 3);
    // A `//` and a `/*` in the line's first string don't start comments,
    // and a `*/` in it doesn't end one.
    let parsed = DefaultProperties::parse("S=\"/* x */\"\nT=\"//\"\nU=\"*/\"");
    let values: Vec<&str> = parsed
        .assignments
        .iter()
        .map(|a| a.value.as_str())
        .collect();
    assert_eq!(values, ["\"/* x */\"", "\"//\"", "\"*/\""]);
    // A comment that opens and closes in a later string: the rest is
    // comment.
    let parsed = DefaultProperties::parse("V=1 /* \"*/\"\nW=2\n*/X=3");
    let names: Vec<&str> = parsed.assignments.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["V", "X"]);
    // Nested block comments on later lines.
    let parsed = DefaultProperties::parse("/*\n/*\n*/\nY=1\n*/\nZ=2");
    let names: Vec<&str> = parsed.assignments.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Z"]);
    // A line that's only a comment.
    assert!(
        DefaultProperties::parse("// nothing\n")
            .assignments
            .is_empty()
    );
    // Characters bigger than a byte keep offsets right.
    let text = "S=\"é\"\nT=1";
    let parsed = DefaultProperties::parse(text);
    assert_eq!(&text[parsed.assignments[1].span.clone()], "T=1");
}

fn class() -> Arc<Layout> {
    let mut skins = prop("Skins", Type::OBJECT);
    skins.array_dim = 2;
    Arc::new(Layout::new(
        "Thing",
        vec![
            prop("Health", Type::Int),
            skins,
            prop("Names", Type::Array(Box::new(Type::Str))),
            prop("__OnClick__Delegate", Type::Delegate),
            prop("Name", Type::Str),
            prop("Pos", Type::Struct(point())),
            prop("NotADelegate", Type::Int),
        ],
    ))
}

fn assignments(text: &str) -> Vec<Assignment> {
    DefaultProperties::parse(text).assignments
}

#[test]
fn defaultproperties_import_as_the_engine_imports_them() {
    let mut values = Values::zero(class());
    let applied = import_properties(
        &mut values,
        &assignments(
            "Health=5\nhealth=6\nSkins(1)=Texture'Pkg.Glow'\nSkins(2)=Texture'Pkg.X'\n\
             Names(2)=\"c\"\nNames(0)=\"a\"\nOnClick=Go\nName=\"Me\"\nNope=1\n\
             Pos=(X=3)\nSkins=Texture'Pkg.First'\nSkins(0)=Texture'Pkg.Again'\n\
             __OnClick__Delegate=Menu.Go\nNotADelegate=2",
        ),
        "Menu",
        &World,
    );
    assert_eq!(
        applied,
        [
            Applied::Property(0),
            Applied::Again,
            Applied::Property(1),
            Applied::OutOfBounds,
            Applied::Property(2),
            Applied::Property(2),
            Applied::Property(3),
            Applied::Name,
            Applied::Unknown,
            Applied::Property(5),
            Applied::Property(1),
            // `Skins` and `Skins(0)` are different subscripts.
            Applied::Property(1),
            Applied::Again,
            Applied::Property(6),
        ]
    );
    assert_eq!(values.find("Health", 0), Some(&Value::Int(5)));
    assert_eq!(
        values.find("Skins", 0),
        Some(&Value::Object(Some(ObjectPath::new(
            "Texture",
            "Pkg.Again"
        ))))
    );
    assert_eq!(
        values.find("Names", 0),
        Some(&Value::Array(vec![
            Value::Str("a".into()),
            Value::Str(String::new()),
            Value::Str("c".into()),
        ]))
    );
    assert_eq!(
        values.find("__OnClick__Delegate", 0),
        Some(&Value::Delegate {
            object: Some(ObjectPath::new("Class", "Pkg.Menu")),
            function: "Go".to_string(),
        })
    );
    // `Name` is never imported.
    assert_eq!(values.find("Name", 0), Some(&Value::Str(String::new())));
    assert_eq!(find_property(values.layout(), "OnClick"), Some(3));
    assert_eq!(find_property(values.layout(), "NotADelegate"), Some(6));
    assert_eq!(find_property(values.layout(), "Nope"), None);
}

#[test]
fn defaults_into_values_that_are_unknown() {
    let mut values = Values::zero(class());
    values.set(2, 0, Value::Unknown);
    let mut tiny = prop("Tiny", Type::Array(Box::new(Type::Int)));
    tiny.array_dim = 0;
    let mut gone = prop("Gone", Type::Delegate);
    gone.array_dim = 0;
    let mut nothing = prop("Nothing", Type::Int);
    nothing.array_dim = 0;
    let layout = Arc::new(Layout::new("Odd", vec![tiny, gone, nothing]));
    let mut odd = Values::zero(layout);
    let applied = import_properties(
        &mut odd,
        &assignments("Tiny(0)=1\nGone=None\nNothing=1"),
        "Odd",
        &World,
    );
    // Without a subscript, a property with no elements isn't out of
    // bounds, but nothing is set.
    assert_eq!(
        applied,
        [
            Applied::Property(0),
            Applied::Property(1),
            Applied::Property(2)
        ]
    );
    // An unknown array stays unknown when an element is set.
    import_properties(&mut values, &assignments("Names(1)=\"b\""), "Menu", &World);
    assert_eq!(values.find("Names", 0), Some(&Value::Unknown));
    // A delegate set to `None`.
    import_properties(&mut values, &assignments("OnClick=None"), "Menu", &World);
    assert_eq!(
        values.find("__OnClick__Delegate", 0),
        Some(&Value::zero(&Type::Delegate))
    );
}

/// Finds `Engine.Texture` as a class when asked for one, and as something
/// else otherwise, as `StaticFindObject` with the property's class does.
struct Named;

impl Resolve for Named {
    fn object(&self, class: Option<&str>, path: &str) -> Found<ObjectPath> {
        match class {
            Some(class) => Found::Is(ObjectPath::new(class, path)),
            None => Found::Is(ObjectPath::new("ObjectProperty", "Engine.Other.Texture")),
        }
    }

    fn delegate(&self, _: &str, _: &str) -> Found<(ObjectPath, String)> {
        Found::Unknown
    }
}

#[test]
fn a_class_propertys_bare_value_is_a_class() {
    let class = Type::Object {
        class: Some("Core.Class".to_string()),
        meta_class: Some("Engine.Texture".to_string()),
    };
    let mut value = Value::zero(&class);
    import(&class, "Engine.Texture", &mut value, &Named).unwrap();
    assert_eq!(
        value,
        Value::Object(Some(ObjectPath::new("Class", "Engine.Texture")))
    );
    // An object property's isn't told a class.
    let object = Type::Object {
        class: Some("Engine.Material".to_string()),
        meta_class: None,
    };
    import(&object, "Engine.Texture", &mut value, &Named).unwrap();
    assert_eq!(
        value,
        Value::Object(Some(ObjectPath::new(
            "ObjectProperty",
            "Engine.Other.Texture"
        )))
    );
}
