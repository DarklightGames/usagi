//! Types, layouts, values, and comparing them as the engine does.

use std::collections::HashSet;
use std::sync::Arc;

use usagi_runtime::{
    CPF_LOCALIZED, CPF_NATIVE, CPF_NO_EXPORT, CPF_TRANSIENT, Change, Enum, Layout, ObjectPath,
    Property, Type, Value, Values, identical,
};

fn prop(name: &str, ty: Type) -> Property {
    Property::new(name, 1, 0, ty)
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

fn object(path: &str) -> Value {
    Value::Object(Some(ObjectPath::new("Texture", path)))
}

#[test]
fn enums_find_values_in_any_case() {
    let e = Enum {
        name: "ERole".to_string(),
        values: vec!["ROLE_None".to_string(), "ROLE_Authority".to_string()],
    };
    assert_eq!(e.value("role_authority"), Some(1));
    assert_eq!(e.value("ROLE_Nope"), None);
    // An enum can't have more than 256 values a byte can hold.
    let big = Enum {
        name: "EBig".to_string(),
        values: (0..300).map(|i| format!("V{}", i)).collect(),
    };
    assert_eq!(big.value("V255"), Some(255));
    assert_eq!(big.value("V256"), None);
}

#[test]
fn properties_flags() {
    let mut p = prop("Health", Type::Int);
    assert!(p.is_stored() && p.is_ported() && !p.is_localized());
    p.flags = CPF_NATIVE;
    assert!(!p.is_stored() && !p.is_ported());
    // In a category, a native or transient property is still exported.
    p.category = Some("Display".to_string());
    assert!(!p.is_stored() && p.is_ported());
    p.flags = CPF_TRANSIENT | CPF_LOCALIZED;
    assert!(!p.is_stored() && p.is_localized());
    p.flags = CPF_NO_EXPORT;
    assert!(p.is_stored() && !p.is_ported());
    // `Class` is never exported.
    assert!(!prop("Class", Type::OBJECT).is_ported());
}

#[test]
fn delegates_are_named_by_their_delegate() {
    assert_eq!(
        prop("__OnClick__Delegate", Type::Delegate).text_name(),
        "OnClick"
    );
    assert_eq!(prop("Plain", Type::Delegate).text_name(), "Plain");
    assert_eq!(prop("__Odd", Type::Delegate).text_name(), "__Odd");
    assert_eq!(
        prop("__OnClick__Delegate", Type::Int).text_name(),
        "__OnClick__Delegate"
    );
}

#[test]
fn layouts_have_a_slot_for_each_element() {
    let mut skins = prop("Skins", Type::OBJECT);
    skins.array_dim = 3;
    let layout = Layout::new(
        "Actor",
        vec![prop("A", Type::Int), skins, prop("B", Type::Int)],
    );
    assert_eq!(layout.name(), "Actor");
    assert_eq!(layout.properties().len(), 3);
    assert_eq!(layout.slots(), 5);
    assert_eq!(layout.find("skins"), Some(1));
    assert_eq!(layout.find("Nope"), None);
    assert_eq!(layout.slot(1, 2), Some(3));
    assert_eq!(layout.slot(1, 3), None);
    assert_eq!(layout.slot(2, 0), Some(4));
    assert_eq!(layout.slot(3, 0), None);
}

#[test]
fn inherited_properties_are_matched_by_place() {
    let parent = Layout::new("Object", vec![prop("Name", Type::Name)]);
    // A subclass's own `Name` isn't the inherited one.
    let child = Layout::new(
        "Emitter",
        vec![prop("Name", Type::Str), prop("Name", Type::Name)],
    );
    assert_eq!(child.inherited(&parent, 0), None);
    assert_eq!(child.inherited(&parent, 1), Some(0));
    assert_eq!(child.inherited(&parent, 2), None);
    // A layout that doesn't end with its parent's has nothing inherited.
    let other = Layout::new("Other", vec![prop("Tag", Type::Name)]);
    assert_eq!(other.inherited(&parent, 0), None);
    assert_eq!(parent.inherited(&child, 0), None);
}

#[test]
fn object_paths_compare_in_any_case() {
    let a = ObjectPath::new("Texture", "MyPkg.Walls.Brick");
    let b = ObjectPath::new("texture", "mypkg.walls.brick");
    assert_eq!(a, b);
    assert_ne!(a, ObjectPath::new("Texture", "MyPkg.Walls.Stone"));
    assert_eq!(HashSet::from([a.clone(), b]).len(), 1);
    assert_eq!(a.name(), "Brick");
    assert_eq!(a.to_string(), "Texture'MyPkg.Walls.Brick'");
}

#[test]
fn zeros() {
    let e = Arc::new(Enum {
        name: "E".to_string(),
        values: vec![],
    });
    assert_eq!(Value::zero(&Type::Byte(Some(e))), Value::Byte(0));
    assert_eq!(Value::zero(&Type::Int), Value::Int(0));
    assert_eq!(Value::zero(&Type::Pointer), Value::Int(0));
    assert_eq!(Value::zero(&Type::Bool), Value::Bool(false));
    assert_eq!(Value::zero(&Type::Float), Value::Float(0.0));
    assert_eq!(Value::zero(&Type::OBJECT), Value::Object(None));
    assert_eq!(Value::zero(&Type::Name), Value::Name("None".to_string()));
    assert_eq!(Value::zero(&Type::Str), Value::Str(String::new()));
    assert_eq!(
        Value::zero(&Type::Delegate),
        Value::Delegate {
            object: None,
            function: "None".to_string()
        }
    );
    assert_eq!(
        Value::zero(&Type::Array(Box::new(Type::Int))),
        Value::Array(vec![])
    );
    assert_eq!(
        Value::zero(&Type::Struct(vector())),
        Value::Struct(vec![Value::Float(0.0); 3])
    );
    assert_eq!(Value::zero(&Type::Map), Value::Unknown);
    assert_eq!(Value::zero(&Type::Unknown), Value::Unknown);
}

#[test]
fn identical_as_the_engine_compares() {
    use Value::*;
    let same = |ty: &Type, a: &Value, b: &Value| identical(ty, a, b);
    assert_eq!(same(&Type::Byte(None), &Byte(1), &Byte(1)), Some(true));
    assert_eq!(same(&Type::Byte(None), &Byte(1), &Byte(2)), Some(false));
    assert_eq!(same(&Type::Int, &Int(1), &Int(2)), Some(false));
    assert_eq!(same(&Type::Pointer, &Int(0), &Int(0)), Some(true));
    assert_eq!(same(&Type::Bool, &Bool(true), &Bool(true)), Some(true));
    // Floats as numbers.
    assert_eq!(same(&Type::Float, &Float(0.0), &Float(-0.0)), Some(true));
    assert_eq!(
        same(&Type::Float, &Float(f32::NAN), &Float(f32::NAN)),
        Some(false)
    );
    // Names without case, strings with it.
    let name = |s: &str| Name(s.to_string());
    assert_eq!(same(&Type::Name, &name("Foo"), &name("FOO")), Some(true));
    let text = |s: &str| Str(s.to_string());
    assert_eq!(same(&Type::Str, &text("Foo"), &text("FOO")), Some(false));
    assert_eq!(same(&Type::Str, &text("Foo"), &text("Foo")), Some(true));
    // Objects by path.
    assert_eq!(
        same(&Type::OBJECT, &object("A.B"), &object("a.b")),
        Some(true)
    );
    assert_eq!(
        same(&Type::OBJECT, &object("A.B"), &Object(None)),
        Some(false)
    );
    let delegate = |object: Option<&str>, function: &str| Delegate {
        object: object.map(|path| ObjectPath::new("Class", path)),
        function: function.to_string(),
    };
    assert_eq!(
        same(
            &Type::Delegate,
            &delegate(None, "Go"),
            &delegate(None, "go")
        ),
        Some(true)
    );
    assert_eq!(
        same(
            &Type::Delegate,
            &delegate(Some("A.B"), "Go"),
            &delegate(None, "Go")
        ),
        Some(false)
    );
    // Maps are always the same, whatever their values.
    assert_eq!(same(&Type::Map, &Unknown, &Int(3)), Some(true));
    // An unknown value, or one of another type, is neither.
    assert_eq!(same(&Type::Int, &Unknown, &Int(0)), None);
    assert_eq!(same(&Type::Int, &Float(0.0), &Int(0)), None);
    assert_eq!(same(&Type::Unknown, &Int(0), &Int(0)), None);
}

#[test]
fn arrays_compare_element_by_element() {
    use Value::*;
    let ty = Type::Array(Box::new(Type::Int));
    assert_eq!(
        identical(&ty, &Array(vec![Int(1)]), &Array(vec![Int(1)])),
        Some(true)
    );
    assert_eq!(
        identical(&ty, &Array(vec![Int(1)]), &Array(vec![Int(1), Int(2)])),
        Some(false)
    );
    // An unknown element makes the result unknown, unless another differs.
    assert_eq!(
        identical(
            &ty,
            &Array(vec![Unknown, Int(1)]),
            &Array(vec![Int(1), Int(1)])
        ),
        None
    );
    assert_eq!(
        identical(
            &ty,
            &Array(vec![Unknown, Int(1)]),
            &Array(vec![Int(1), Int(2)])
        ),
        Some(false)
    );
}

#[test]
fn structs_compare_every_slot() {
    use Value::*;
    let mut hidden = prop("Hidden", Type::Int);
    hidden.flags = CPF_NATIVE;
    hidden.array_dim = 2;
    let layout = Arc::new(Layout::new("S", vec![prop("A", Type::Int), hidden]));
    let ty = Type::Struct(layout);
    let s = |values: [i32; 3]| Struct(values.iter().map(|&v| Int(v)).collect());
    assert_eq!(identical(&ty, &s([1, 2, 3]), &s([1, 2, 3])), Some(true));
    // Native members count too.
    assert_eq!(identical(&ty, &s([1, 2, 3]), &s([1, 2, 4])), Some(false));
    // A struct value that doesn't fit the layout is unknown.
    assert_eq!(identical(&ty, &Struct(vec![Int(1)]), &s([1, 2, 3])), None);
    assert_eq!(identical(&ty, &s([1, 2, 3]), &Struct(vec![Int(1)])), None);
}

#[test]
fn values_get_and_set() {
    let mut skins = prop("Skins", Type::OBJECT);
    skins.array_dim = 2;
    let layout = Arc::new(Layout::new("Actor", vec![prop("Health", Type::Int), skins]));
    let mut values = Values::zero(Arc::clone(&layout));
    assert_eq!(values.layout(), &layout);
    assert_eq!(values.find("health", 0), Some(&Value::Int(0)));
    assert_eq!(values.find("Nope", 0), None);
    assert!(values.set(1, 1, object("A.B")));
    assert!(!values.set(1, 2, object("A.B")));
    assert_eq!(values.get(1, 1), Some(&object("A.B")));
    *values.get_mut(0, 0).unwrap() = Value::Int(5);
    assert_eq!(
        values.into_slots(),
        vec![Value::Int(5), Value::Object(None), object("A.B")]
    );
}

#[test]
fn subclasses_inherit_their_parents_values() {
    let parent_layout = Arc::new(Layout::new("Base", vec![prop("Health", Type::Int)]));
    let mut parent = Values::zero(Arc::clone(&parent_layout));
    parent.set(0, 0, Value::Int(100));
    let child_layout = Arc::new(Layout::new(
        "Child",
        vec![prop("Speed", Type::Float), prop("Health", Type::Int)],
    ));
    let child = Values::inherit(child_layout, &parent);
    assert_eq!(child.find("Speed", 0), Some(&Value::Float(0.0)));
    assert_eq!(child.find("Health", 0), Some(&Value::Int(100)));
    assert_eq!(child.inherited(&parent, 1, 0), Some(&Value::Int(100)));
    assert_eq!(child.inherited(&parent, 0, 0), None);
}

#[test]
fn changes_are_what_the_engine_would_save() {
    let mut native = prop("Native", Type::Int);
    native.flags = CPF_NATIVE;
    let mut skins = prop("Skins", Type::OBJECT);
    skins.array_dim = 2;
    let parent_layout = Arc::new(Layout::new(
        "Base",
        vec![native.clone(), skins.clone(), prop("Health", Type::Int)],
    ));
    let mut parent = Values::zero(Arc::clone(&parent_layout));
    parent.set(2, 0, Value::Int(100));
    let child_layout = Arc::new(Layout::new(
        "Child",
        vec![
            prop("Speed", Type::Float),
            prop("Mystery", Type::Int),
            native,
            skins,
            prop("Health", Type::Int),
        ],
    ));
    let mut child = Values::inherit(child_layout, &parent);
    // No changes yet.
    assert_eq!(child.changes(Some(&parent)), vec![]);
    child.set(0, 0, Value::Float(1.0));
    child.set(1, 0, Value::Unknown);
    child.set(2, 0, Value::Int(7));
    child.set(3, 1, object("A.B"));
    child.set(4, 0, Value::Int(100));
    assert_eq!(
        child.changes(Some(&parent)),
        vec![
            Change {
                property: 0,
                index: 0,
                known: true
            },
            Change {
                property: 1,
                index: 0,
                known: false
            },
            Change {
                property: 3,
                index: 1,
                known: true
            },
        ]
    );
    // Without a parent, everything is compared with zero.
    assert_eq!(child.changes(None).len(), 4);
}

#[test]
fn enum_values_are_found_as_a_user_would_write_them() {
    let e = Enum {
        name: "ELODSet".to_string(),
        values: ["LODSET_None", "LODSET_World", "LODSET_Lightmap"]
            .map(String::from)
            .to_vec(),
    };
    // A name, in any case; its part after the prefix; its number.
    assert_eq!(e.find("LODSET_world"), Some(1));
    assert_eq!(e.find("lightmap"), Some(2));
    assert_eq!(e.find("None"), Some(0));
    assert_eq!(e.find("2"), Some(2));
    // Not a value, a number past the end, and a part that isn't after a `_`.
    assert_eq!(e.find("3"), None);
    assert_eq!(e.find("-1"), None);
    assert_eq!(e.find("Nope"), None);
    assert_eq!(e.find("map"), None);
    // Past what a byte holds, a value that matches is still not one.
    let big = Enum {
        name: "EBig".to_string(),
        values: (0..300).map(|i| format!("E_V{}", i)).collect(),
    };
    assert_eq!(big.find("V299"), None);
    assert_eq!(big.find("V255"), Some(255));
}

#[test]
fn only_a_struct_has_members() {
    let value = Value::Struct(vec![Value::Int(1), Value::Bool(true)]);
    assert_eq!(
        value.members(),
        Some(&[Value::Int(1), Value::Bool(true)][..])
    );
    assert_eq!(Value::Unknown.members(), None);
}
