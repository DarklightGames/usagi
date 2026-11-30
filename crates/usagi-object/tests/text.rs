//! Values as text, as the engine exports them.

use std::sync::Arc;

use usagi_object::text::{Flags, export_element, export_properties, export_value};
use usagi_object::{
    CPF_LOCALIZED, CPF_NATIVE, Enum, Layout, ObjectPath, Property, Type, Value, Values,
};

fn prop(name: &str, ty: Type) -> Property {
    Property {
        name: name.to_string(),
        array_dim: 1,
        flags: 0,
        has_category: false,
        ty,
    }
}

fn plain(ty: &Type, value: &Value) -> String {
    export_value(ty, value, None, Flags::default())
}

fn delimited(ty: &Type, value: &Value) -> String {
    export_value(ty, value, None, Flags::DELIMITED)
}

fn vector() -> Arc<Layout> {
    Arc::new(Layout::new(
        "Vector",
        vec![
            prop("X", Type::Float),
            prop("Y", Type::Float),
            prop("Z", Type::Float),
        ],
    ))
}

fn floats(values: &[f32]) -> Value {
    Value::Struct(values.iter().map(|&v| Value::Float(v)).collect())
}

#[test]
fn simple_values() {
    use Value::*;
    let role = Arc::new(Enum {
        name: "ERole".to_string(),
        values: vec!["ROLE_None".to_string(), "ROLE_Authority".to_string()],
    });
    assert_eq!(
        plain(&Type::Byte(Some(role.clone())), &Byte(1)),
        "ROLE_Authority"
    );
    assert_eq!(plain(&Type::Byte(Some(role)), &Byte(9)), "(INVALID)");
    assert_eq!(plain(&Type::Byte(None), &Byte(9)), "9");
    assert_eq!(plain(&Type::Int, &Int(-3)), "-3");
    assert_eq!(plain(&Type::Bool, &Bool(true)), "True");
    assert_eq!(plain(&Type::Bool, &Bool(false)), "False");
    assert_eq!(plain(&Type::Float, &Float(1.5)), "1.500000");
    assert_eq!(plain(&Type::Float, &Float(-0.0)), "-0.000000");
    assert_eq!(
        plain(
            &Type::Object,
            &Object(Some(ObjectPath::new("Texture", "Pkg.Brick")))
        ),
        "Texture'Pkg.Brick'"
    );
    assert_eq!(plain(&Type::Object, &Object(None)), "None");
    assert_eq!(
        plain(
            &Type::Delegate,
            &Delegate {
                object: Some(ObjectPath::new("Class", "Pkg.Menu")),
                function: "OnClick".to_string()
            }
        ),
        "Menu.OnClick"
    );
    assert_eq!(
        plain(
            &Type::Delegate,
            &Delegate {
                object: None,
                function: "OnClick".to_string()
            }
        ),
        "None.None"
    );
    assert_eq!(plain(&Type::Int, &Unknown), "<unknown>");
}

#[test]
fn strings_and_names_are_quoted_when_delimited() {
    let text = |s: &str| Value::Str(s.to_string());
    let name = |s: &str| Value::Name(s.to_string());
    assert_eq!(plain(&Type::Str, &text("Hi")), "Hi");
    assert_eq!(delimited(&Type::Str, &text("Hi")), "\"Hi\"");
    assert_eq!(delimited(&Type::Str, &text("")), "");
    assert_eq!(plain(&Type::Name, &name("Foo")), "Foo");
    assert_eq!(delimited(&Type::Name, &name("Foo")), "\"Foo\"");
    assert_eq!(delimited(&Type::Name, &name("none")), "");
}

#[test]
fn arrays() {
    let ty = Type::Array(Box::new(Type::Str));
    let texts =
        |items: &[&str]| Value::Array(items.iter().map(|s| Value::Str(s.to_string())).collect());
    assert_eq!(plain(&ty, &texts(&["A", "", "B"])), "(\"A\",,\"B\")");
    assert_eq!(plain(&ty, &texts(&[])), "");
    // Localized only: elements the same as the default's are left empty.
    let localized = Flags {
        delimited: false,
        localized_only: true,
    };
    assert_eq!(
        export_value(
            &ty,
            &texts(&["A", "B", "C"]),
            Some(&texts(&["A", "X"])),
            localized
        ),
        "(,\"B\",\"C\")"
    );
    // A default that isn't an array is as good as none.
    assert_eq!(
        export_value(&ty, &texts(&["A"]), Some(&Value::Int(0)), localized),
        "(\"A\")"
    );
}

#[test]
fn structs_leave_out_members_that_are_the_same() {
    let ty = Type::Struct(vector());
    assert_eq!(
        plain(&ty, &floats(&[2.0, 0.0, 0.5])),
        "(X=2.000000,Z=0.500000)"
    );
    assert_eq!(plain(&ty, &floats(&[0.0, 0.0, 0.0])), "");
    assert_eq!(
        export_value(
            &ty,
            &floats(&[2.0, 1.0, 0.5]),
            Some(&floats(&[2.0, 0.0, 0.0])),
            Flags::default()
        ),
        "(Y=1.000000,Z=0.500000)"
    );
    // A default that doesn't fit is as good as none.
    assert_eq!(
        export_value(
            &ty,
            &floats(&[2.0, 0.0, 0.0]),
            Some(&floats(&[1.0])),
            Flags::default()
        ),
        "(X=2.000000)"
    );
    // A value that doesn't fit is unknown.
    assert_eq!(plain(&ty, &floats(&[1.0])), "<unknown>");
    // Native members aren't exported; static arrays' elements are indexed.
    let mut native = prop("Native", Type::Int);
    native.flags = CPF_NATIVE;
    let mut codes = prop("Code", Type::Int);
    codes.array_dim = 2;
    let ty = Type::Struct(Arc::new(Layout::new("Field", vec![native, codes])));
    let value = Value::Struct(vec![Value::Int(1), Value::Int(0), Value::Int(4)]);
    assert_eq!(plain(&ty, &value), "(Code[1]=4)");
}

#[test]
fn elements_are_exported_unless_the_same() {
    let p = prop("Health", Type::Int);
    assert_eq!(
        export_element(&p, &Value::Int(0), None, Flags::default()),
        None
    );
    assert_eq!(
        export_element(&p, &Value::Int(5), None, Flags::default()),
        Some("5".to_string())
    );
    assert_eq!(
        export_element(&p, &Value::Int(5), Some(&Value::Int(5)), Flags::default()),
        None
    );
    assert_eq!(
        export_element(&p, &Value::Unknown, None, Flags::default()),
        Some("<unknown>".to_string())
    );
    // Localized only.
    let localized = Flags {
        delimited: true,
        localized_only: true,
    };
    assert_eq!(export_element(&p, &Value::Int(5), None, localized), None);
    let mut title = prop("Title", Type::Str);
    title.flags = CPF_LOCALIZED;
    assert_eq!(
        export_element(&title, &Value::Str("Hi".to_string()), None, localized),
        Some("\"Hi\"".to_string())
    );
}

#[test]
fn properties_as_defaultproperties() {
    let mut skins = prop("Skins", Type::Object);
    skins.array_dim = 2;
    let mut native = prop("Native", Type::Int);
    native.flags = CPF_NATIVE;
    let base = Arc::new(Layout::new(
        "Base",
        vec![
            prop("Names", Type::Array(Box::new(Type::Str))),
            skins.clone(),
            prop("Health", Type::Int),
        ],
    ));
    let mut parent = Values::zero(Arc::clone(&base));
    parent.set(
        0,
        0,
        Value::Array(vec![
            Value::Str("A".to_string()),
            Value::Str("B".to_string()),
        ]),
    );
    parent.set(2, 0, Value::Int(100));
    let child_layout = Arc::new(Layout::new(
        "Child",
        vec![
            prop("__OnClick__Delegate", Type::Delegate),
            native,
            prop("Location", Type::Struct(vector())),
            prop("Names", Type::Array(Box::new(Type::Str))),
            skins,
            prop("Health", Type::Int),
        ],
    ));
    let mut child = Values::inherit(child_layout, &parent);
    child.set(
        0,
        0,
        Value::Delegate {
            object: Some(ObjectPath::new("Class", "Pkg.Child")),
            function: "Clicked".to_string(),
        },
    );
    child.set(1, 0, Value::Int(3));
    child.set(2, 0, floats(&[1.0, 0.0, 0.0]));
    child.set(
        3,
        0,
        Value::Array(vec![
            Value::Str("A".to_string()),
            Value::Str("C".to_string()),
            Value::Str("D".to_string()),
        ]),
    );
    child.set(
        4,
        1,
        Value::Object(Some(ObjectPath::new("Shader", "Pkg.Glow"))),
    );
    assert_eq!(
        export_properties(&child, Some(&parent)),
        vec![
            "OnClick=Child.Clicked",
            "Location=(X=1.000000)",
            "Names(1)=\"C\"",
            "Names(2)=\"D\"",
            "Skins(1)=Shader'Pkg.Glow'",
        ]
    );
    // Against zero, with no parent: the inherited values too.
    assert_eq!(
        export_properties(&child, None)[2..],
        [
            "Names(0)=\"A\"",
            "Names(1)=\"C\"",
            "Names(2)=\"D\"",
            "Skins(1)=Shader'Pkg.Glow'",
            "Health=100",
        ]
    );
    // An array of unknown elements still exports its elements.
    let mut unknown = child.clone();
    unknown.set(3, 0, Value::Unknown);
    assert!(export_properties(&unknown, Some(&parent)).contains(&"Names=<unknown>".to_string()));
}
