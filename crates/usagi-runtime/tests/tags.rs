//! Values from tags alone.

/// The package builder `usagi-pkg`'s tests use.
#[path = "../../usagi-pkg/tests/common/mod.rs"]
mod common;

use common::builder::*;
use usagi_pkg::{ObjectRef, Package, Property as Tag, PropertyType, Reading, Value as V};
use usagi_runtime::{ObjectPath, Type, Value, tag_values, text};

fn tag(name: &str, array_index: u32, value: V) -> Tag {
    Tag {
        name: name.to_string(),
        kind: PropertyType::Int,
        struct_name: None,
        array_index,
        offset: 0,
        value_offset: 0,
        size: 0,
        tag_size: 0,
        value,
        reading: Reading::Undeclared,
    }
}

/// A package `Walls` with a texture `Brick`.
fn package() -> Package {
    let mut b = Builder::new();
    let engine = b.package("Engine");
    let texture = b.import("Core", "Class", engine, "Texture");
    b.export(texture, 0, "Brick");
    let mut package = Package::from_bytes(&b.bytes()).unwrap();
    package.name = "Walls".to_string();
    package
}

#[test]
fn each_kind_of_value() {
    let package = package();
    let brick = ObjectRef::Export(0);
    let tags = vec![
        tag("B", 0, V::Byte(3)),
        tag("I", 0, V::Int(-1)),
        tag("F", 0, V::Float(0.5)),
        tag("T", 0, V::Bool(true)),
        tag("O", 0, V::Object(brick)),
        tag("N", 0, V::Name("Idle".into())),
        tag("S", 0, V::Str("hi".into())),
        tag(
            "D",
            0,
            V::Delegate {
                object: ObjectRef::Null,
                function: "Go".into(),
            },
        ),
        tag(
            "V",
            0,
            V::Vector {
                x: 1.0,
                y: 2.0,
                z: 3.0,
            },
        ),
        tag(
            "R",
            0,
            V::Rotator {
                pitch: 1,
                yaw: 2,
                roll: 3,
            },
        ),
        tag(
            "C",
            0,
            V::Color {
                r: 1,
                g: 2,
                b: 3,
                a: 4,
            },
        ),
        tag(
            "Bytes",
            0,
            V::Array {
                len: 2,
                data: vec![7, 8],
            },
        ),
        tag(
            "Wide",
            0,
            V::Array {
                len: 1,
                data: vec![0; 4],
            },
        ),
        tag("Raw", 0, V::Raw(vec![1])),
    ];
    let values = tag_values("Thing", &package, &tags);
    assert_eq!(values.layout().name(), "Thing");
    let text = |name: &str| {
        let i = values.layout().find(name).unwrap();
        let ty = &values.layout().properties()[i].ty;
        text::export_value(ty, values.get(i, 0).unwrap(), None, text::Flags::default())
    };
    let expected = [
        ("B", "3"),
        ("I", "-1"),
        ("F", "0.500000"),
        ("T", "True"),
        ("O", "Texture'Walls.Brick'"),
        ("N", "Idle"),
        ("S", "hi"),
        ("D", "None.None"),
        ("V", "(X=1.000000,Y=2.000000,Z=3.000000)"),
        ("R", "(Pitch=1,Yaw=2,Roll=3)"),
        ("C", "(B=3,G=2,R=1,A=4)"),
        ("Bytes", "(7,8)"),
    ];
    for (name, want) in expected {
        assert_eq!(text(name), want, "{}", name);
    }
    assert_eq!(values.find("Wide", 0), Some(&Value::Unknown));
    assert_eq!(values.find("Raw", 0), Some(&Value::Unknown));
    assert_eq!(
        values.find("O", 0),
        Some(&Value::Object(Some(ObjectPath::new(
            "Texture",
            "Walls.Brick"
        ))))
    );
}

#[test]
fn arrays_and_disagreements() {
    let package = package();
    let tags = vec![
        // A static array with a gap; then a tag of another type.
        tag("A", 0, V::Int(1)),
        tag("A", 2, V::Int(3)),
        tag("A", 1, V::Float(2.0)),
        // A list, with an element of another type; an empty one.
        tag("L", 0, V::List(vec![V::Int(1), V::Float(2.0)])),
        tag("E", 0, V::List(Vec::new())),
    ];
    let values = tag_values("", &package, &tags);
    let a = values.layout().find("A").unwrap();
    assert_eq!(values.layout().properties()[a].array_dim, 3);
    assert_eq!(values.get(a, 0), Some(&Value::Int(1)));
    assert_eq!(values.get(a, 1), Some(&Value::Unknown));
    assert_eq!(values.get(a, 2), Some(&Value::Int(3)));
    assert_eq!(
        values.find("L", 0),
        Some(&Value::Array(vec![Value::Int(1), Value::Unknown]))
    );
    let e = values.layout().find("E").unwrap();
    assert_eq!(
        values.layout().properties()[e].ty,
        Type::Array(Box::new(Type::Unknown))
    );
}

#[test]
fn structs_and_arrays_of_them() {
    let package = package();
    let first = vec![tag("X", 0, V::Int(1)), tag("Y", 0, V::Int(2))];
    // Another element: no `X`, a `Y` of another type, and a `Z`.
    let second = vec![tag("Y", 0, V::Float(1.0)), tag("Z", 0, V::Bool(true))];
    let tags = vec![
        tag("P", 0, V::Struct(first.clone())),
        tag("Ps", 0, V::StructArray(vec![first, second])),
    ];
    let values = tag_values("", &package, &tags);
    let i = values.layout().find("P").unwrap();
    let ty = &values.layout().properties()[i].ty;
    assert_eq!(
        text::export_value(ty, values.get(i, 0).unwrap(), None, text::Flags::default()),
        "(X=1,Y=2)"
    );
    let i = values.layout().find("Ps").unwrap();
    let Type::Array(inner) = &values.layout().properties()[i].ty else {
        panic!();
    };
    let Type::Struct(layout) = &**inner else {
        panic!();
    };
    let names: Vec<_> = layout
        .properties()
        .iter()
        .map(|p| p.name.as_str())
        .collect();
    assert_eq!(names, ["X", "Y", "Z"]);
    let Some(Value::Array(elements)) = values.get(i, 0) else {
        panic!();
    };
    assert_eq!(
        elements[0],
        Value::Struct(vec![Value::Int(1), Value::Int(2), Value::Unknown])
    );
    assert_eq!(
        elements[1],
        Value::Struct(vec![Value::Unknown, Value::Unknown, Value::Bool(true)])
    );
}

mod changed {
    use std::sync::Arc;

    use usagi_pkg::{PropertyType, Value as V};
    use usagi_runtime::{
        Layout, ObjectPath, Property, TagError, Type, Value, Values, changed_tags,
    };

    fn prop(name: &str, ty: Type) -> Property {
        Property::new(name, 1, 0, ty)
    }

    fn members(name: &str, members: &[(&str, Type)]) -> Type {
        Type::Struct(Arc::new(Layout::new(
            name,
            members.iter().map(|(n, t)| prop(n, t.clone())).collect(),
        )))
    }

    /// The tags of a class of one property, with its value changed from
    /// zero to `value`.
    fn tags_of(ty: Type, value: Value) -> Result<Vec<usagi_pkg::Property>, TagError> {
        let layout = Arc::new(Layout::new("Thing", vec![prop("P", ty)]));
        let parent = Values::zero(Arc::clone(&layout));
        let mut values = Values::zero(layout);
        assert!(values.set(0, 0, value));
        changed_tags(&values, &parent)
    }

    fn error(ty: Type, value: Value) -> String {
        tags_of(ty, value).unwrap_err().to_string()
    }

    #[test]
    fn what_differs_from_the_parent_is_a_tag() {
        let cases = [
            (
                Type::Byte(None),
                Value::Byte(3),
                PropertyType::Byte,
                V::Byte(3),
            ),
            (Type::Int, Value::Int(-4), PropertyType::Int, V::Int(-4)),
            (
                Type::Bool,
                Value::Bool(true),
                PropertyType::Bool,
                V::Bool(true),
            ),
            (
                Type::Float,
                Value::Float(0.5),
                PropertyType::Float,
                V::Float(0.5),
            ),
            (
                Type::Name,
                Value::Name("Idle".into()),
                PropertyType::Name,
                V::Name("Idle".into()),
            ),
            (
                Type::Str,
                Value::Str("hi".into()),
                PropertyType::Str,
                V::Str("hi".into()),
            ),
        ];
        for (ty, value, kind, expected) in cases {
            let tags = tags_of(ty, value).unwrap();
            assert_eq!(tags.len(), 1);
            assert_eq!((tags[0].name.as_str(), tags[0].kind), ("P", kind));
            assert_eq!(tags[0].value, expected);
            assert_eq!(tags[0].struct_name, None);
        }
        // Nothing changed, nothing saved.
        let layout = Arc::new(Layout::new("Thing", vec![prop("P", Type::Int)]));
        let parent = Values::zero(Arc::clone(&layout));
        assert!(
            changed_tags(&Values::zero(layout), &parent)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_static_array_has_a_tag_for_each_changed_element() {
        let layout = Arc::new(Layout::new(
            "Thing",
            vec![Property::new("P", 3, 0, Type::Int)],
        ));
        let parent = Values::zero(Arc::clone(&layout));
        let mut values = Values::zero(layout);
        values.set(0, 2, Value::Int(9));
        let tags = changed_tags(&values, &parent).unwrap();
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].array_index, 2);
    }

    #[test]
    fn the_structs_the_engine_stores_in_binary_are_tags() {
        // Members in the layout's order, which isn't the tag's.
        let color = members(
            "Color",
            &[
                ("B", Type::Byte(None)),
                ("G", Type::Byte(None)),
                ("R", Type::Byte(None)),
                ("A", Type::Byte(None)),
            ],
        );
        let tags = tags_of(
            color,
            Value::Struct(vec![
                Value::Byte(3),
                Value::Byte(2),
                Value::Byte(1),
                Value::Byte(4),
            ]),
        )
        .unwrap();
        assert_eq!(tags[0].kind, PropertyType::Struct);
        assert_eq!(tags[0].struct_name.as_deref(), Some("Color"));
        assert_eq!(
            tags[0].value,
            V::Color {
                r: 1,
                g: 2,
                b: 3,
                a: 4
            }
        );

        let vector = members(
            "Vector",
            &[("X", Type::Float), ("Y", Type::Float), ("Z", Type::Float)],
        );
        let tags = tags_of(
            vector,
            Value::Struct(vec![
                Value::Float(1.0),
                Value::Float(2.0),
                Value::Float(3.0),
            ]),
        )
        .unwrap();
        assert_eq!(
            tags[0].value,
            V::Vector {
                x: 1.0,
                y: 2.0,
                z: 3.0
            }
        );

        let rotator = members(
            "Rotator",
            &[
                ("Pitch", Type::Int),
                ("Yaw", Type::Int),
                ("Roll", Type::Int),
            ],
        );
        let tags = tags_of(
            rotator,
            Value::Struct(vec![Value::Int(1), Value::Int(2), Value::Int(3)]),
        )
        .unwrap();
        assert_eq!(
            tags[0].value,
            V::Rotator {
                pitch: 1,
                yaw: 2,
                roll: 3
            }
        );
    }

    #[test]
    fn what_isnt_written_is_refused_with_its_name() {
        let point = members("Point", &[("X", Type::Int)]);
        assert_eq!(
            error(point, Value::Struct(vec![Value::Int(1)])),
            "P's struct isn't written as a tag"
        );
        // Structs of the names, without their members.
        let bad_color = members("Color", &[("R", Type::Int)]);
        assert!(error(bad_color, Value::Struct(vec![Value::Int(1)])).contains("no such member"));
        // Members missing after the first ones.
        let short_color = members(
            "Color",
            &[
                ("R", Type::Byte(None)),
                ("G", Type::Byte(None)),
                ("B", Type::Byte(None)),
            ],
        );
        let slots = || vec![Value::Byte(1); 3];
        assert!(error(short_color, Value::Struct(slots())).contains("no such member"));
        let short_color = members("Color", &[("R", Type::Byte(None))]);
        assert!(error(short_color, Value::Struct(vec![Value::Byte(1)])).contains("no such member"));
        let short_color = members("Color", &[("R", Type::Byte(None)), ("G", Type::Byte(None))]);
        assert!(
            error(short_color, Value::Struct(vec![Value::Byte(1); 2])).contains("no such member")
        );
        let short_vector = members("Vector", &[("X", Type::Float)]);
        assert!(
            error(short_vector, Value::Struct(vec![Value::Float(1.0)])).contains("no such member")
        );
        let short_vector = members("Vector", &[("X", Type::Float), ("Y", Type::Float)]);
        assert!(
            error(short_vector, Value::Struct(vec![Value::Float(1.0); 2]))
                .contains("no such member")
        );
        let short_rotator = members("Rotator", &[("Pitch", Type::Int)]);
        assert!(
            error(short_rotator, Value::Struct(vec![Value::Int(1)])).contains("no such member")
        );
        let short_rotator = members("Rotator", &[("Pitch", Type::Int), ("Yaw", Type::Int)]);
        assert!(
            error(short_rotator, Value::Struct(vec![Value::Int(1); 2])).contains("no such member")
        );
        let bad_vector = members("Vector", &[("X", Type::Int)]);
        assert!(error(bad_vector, Value::Struct(vec![Value::Int(1)])).contains("no such member"));
        let bad_rotator = members("Rotator", &[("Pitch", Type::Float)]);
        assert!(
            error(bad_rotator, Value::Struct(vec![Value::Float(1.0)])).contains("no such member")
        );

        let object = Value::Object(Some(ObjectPath::new("Texture", "A.B")));
        assert!(error(Type::OBJECT, object).contains("object"));
        assert!(
            error(
                Type::Array(Box::new(Type::Int)),
                Value::Array(vec![Value::Int(1)])
            )
            .contains("array")
        );
        assert!(error(Type::Pointer, Value::Int(1)).contains("type"));
        // A value whose difference isn't known.
        assert!(error(Type::Unknown, Value::Unknown).contains("has changed, or may have"));
    }
}
