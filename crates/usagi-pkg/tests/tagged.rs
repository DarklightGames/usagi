//! Writing tagged properties.

mod common;

use common::{ExportBytes, PackageBytes, SummaryBytes, index, name};
use usagi_pkg::{
    Error, Names, ObjectRef, Package, Property, PropertyType, Reading, Result, Value,
    write_properties,
};

const NAMES: [&str; 10] = [
    "None", "Count", "Thing", "Inner", "Vector", "Rotator", "Color", "Label", "Items", "Delta",
];

fn package() -> Package {
    let bytes = PackageBytes {
        summary: SummaryBytes::default(),
        names: NAMES.iter().map(|n| name(n)).collect(),
        imports: Vec::new(),
        exports: vec![ExportBytes::default()],
        data: vec![Vec::new()],
    }
    .bytes();
    Package::from_bytes(&bytes).unwrap()
}

/// A name's index in `NAMES`.
fn n(name: &str) -> u8 {
    NAMES.iter().position(|n| *n == name).unwrap() as u8
}

fn prop(name: &str, kind: PropertyType, value: Value) -> Property {
    Property {
        name: name.to_string(),
        kind,
        struct_name: None,
        array_index: 0,
        offset: 0,
        value_offset: 0,
        size: 0,
        tag_size: 0,
        value,
        reading: Reading::Declared,
    }
}

fn structure(name: &str, struct_name: &str, value: Value) -> Property {
    Property {
        struct_name: Some(struct_name.to_string()),
        ..prop(name, PropertyType::Struct, value)
    }
}

fn written(properties: &[Property]) -> Vec<u8> {
    write_properties(properties, &mut &package()).unwrap()
}

fn error(properties: &[Property]) -> String {
    match write_properties(properties, &mut &package()) {
        Err(Error::Unwritable(message)) => message,
        other => panic!("expected an error, got {:?}", other),
    }
}

/// `tail`, then the `None` that ends the properties.
fn ended(mut bytes: Vec<u8>) -> Vec<u8> {
    bytes.push(0);
    bytes
}

#[test]
fn no_properties_are_just_none() {
    assert_eq!(written(&[]), [0]);
}

#[test]
fn scalars() {
    use PropertyType::*;
    let thing = n("Thing");
    let cases = [
        (prop("Count", Int, Value::Int(7)), vec![0x22, 7, 0, 0, 0]),
        (prop("Count", Byte, Value::Byte(5)), vec![0x01, 5]),
        (
            prop("Count", Float, Value::Float(1.0)),
            vec![0x24, 0, 0, 0x80, 0x3F],
        ),
        (
            prop("Count", Name, Value::Name("Thing".into())),
            vec![0x06, thing],
        ),
        (
            prop("Count", Object, Value::Object(ObjectRef::Export(2))),
            vec![0x05, 3],
        ),
        (
            prop("Count", Object, Value::Object(ObjectRef::Null)),
            vec![0x05, 0],
        ),
        (
            prop("Count", Class, Value::Object(ObjectRef::Import(0))),
            vec![0x08, 0x81],
        ),
        (
            prop(
                "Count",
                Delegate,
                Value::Delegate {
                    object: ObjectRef::Export(0),
                    function: "Thing".into(),
                },
            ),
            vec![0x17, 1, thing],
        ),
        // A bool's value is in the tag, and its size is 0.
        (prop("Count", Bool, Value::Bool(true)), vec![0xD3, 0]),
        (prop("Count", Bool, Value::Bool(false)), vec![0x53, 0]),
        // Strings: Latin-1, empty, and UTF-16.
        (
            prop("Count", Str, Value::Str("hi".into())),
            vec![0x2D, 3, b'h', b'i', 0],
        ),
        (
            prop("Count", Str, Value::Str("caf\u{e9}".into())),
            vec![0x5D, 6, 5, b'c', b'a', b'f', 0xE9, 0],
        ),
        (prop("Count", Str, Value::Str(String::new())), vec![0x0D, 0]),
        (
            prop("Count", Str, Value::Str("\u{65e5}".into())),
            vec![0x5D, 5, 0x82, 0xE5, 0x65, 0, 0],
        ),
    ];
    for (property, tag_and_value) in cases {
        let expected = ended([vec![n("Count")], tag_and_value].concat());
        assert_eq!(written(&[property.clone()]), expected, "{:?}", property);
    }
}

#[test]
fn binary_structs() {
    use PropertyType::*;
    let vector = Value::Vector {
        x: 1.0,
        y: 2.0,
        z: 3.0,
    };
    let floats = [1.0f32, 2.0, 3.0]
        .map(|f| f.to_bits().to_le_bytes())
        .concat();
    let tag = |info: u8, name: &str| vec![n("Count"), info, n(name)];
    assert_eq!(
        written(&[structure("Count", "Vector", vector.clone())]),
        ended([tag(0x3A, "Vector"), floats.clone()].concat())
    );
    let rotator = Value::Rotator {
        pitch: -1,
        yaw: 2,
        roll: 3,
    };
    let ints = [-1i32, 2, 3].map(|i| i.to_le_bytes()).concat();
    assert_eq!(
        written(&[structure("Count", "Rotator", rotator.clone())]),
        ended([tag(0x3A, "Rotator"), ints.clone()].concat())
    );
    // A colour is stored `B, G, R, A`.
    let colour = Value::Color {
        r: 1,
        g: 2,
        b: 3,
        a: 4,
    };
    assert_eq!(
        written(&[structure("Count", "Color", colour)]),
        ended([tag(0x2A, "Color"), vec![3, 2, 1, 4]].concat())
    );
    // The types that came before structs.
    assert_eq!(
        written(&[prop("Count", Vector, vector)]),
        ended([vec![n("Count"), 0x3B], floats].concat())
    );
    assert_eq!(
        written(&[prop("Count", Rotator, rotator)]),
        ended([vec![n("Count"), 0x3C], ints].concat())
    );
}

#[test]
fn sizes_pick_the_smallest_form() {
    use PropertyType::*;
    let raw = |len: usize| written(&[structure("Count", "Inner", Value::Raw(vec![9; len]))]);
    // name, info, struct name, then the size if it's in the tag.
    let head = |info: u8, size: Vec<u8>| [vec![n("Count"), info, n("Inner")], size].concat();
    assert_eq!(raw(1)[..3], head(0x0A, vec![]));
    assert_eq!(raw(2)[..3], head(0x1A, vec![]));
    assert_eq!(raw(4)[..3], head(0x2A, vec![]));
    assert_eq!(raw(12)[..3], head(0x3A, vec![]));
    assert_eq!(raw(16)[..3], head(0x4A, vec![]));
    assert_eq!(raw(3)[..4], head(0x5A, vec![3]));
    assert_eq!(raw(255)[..4], head(0x5A, vec![255]));
    assert_eq!(raw(256)[..5], head(0x6A, vec![0, 1]));
    assert_eq!(raw(65535)[..5], head(0x6A, vec![255, 255]));
    assert_eq!(raw(65536)[..7], head(0x7A, vec![0, 0, 1, 0]));
    assert_eq!(raw(65536).len(), 7 + 65536 + 1);
    let _ = Int;
}

#[test]
fn array_indices() {
    use PropertyType::*;
    let at = |array_index: u32| {
        written(&[Property {
            array_index,
            ..prop("Count", Int, Value::Int(0))
        }])
    };
    // name, info, [index], value, None.
    assert_eq!(at(0)[..2], [n("Count"), 0x22]);
    assert_eq!(at(5)[..3], [n("Count"), 0xA2, 5]);
    assert_eq!(at(127)[..3], [n("Count"), 0xA2, 127]);
    assert_eq!(at(128)[..4], [n("Count"), 0xA2, 0x80, 128]);
    assert_eq!(at(16383)[..4], [n("Count"), 0xA2, 0xBF, 0xFF]);
    assert_eq!(at(16384)[..6], [n("Count"), 0xA2, 0xC0, 0, 0x40, 0]);
    assert_eq!(at(0x0102_0304)[..6], [n("Count"), 0xA2, 0xC1, 2, 3, 4]);
}

#[test]
fn tagged_structs() {
    use PropertyType::*;
    let object = |value: ObjectRef| prop("Count", Object, Value::Object(value));
    let small = structure(
        "Thing",
        "Inner",
        Value::Struct(vec![object(ObjectRef::Export(2))]),
    );
    // The nested tag (3 bytes), and the `None` that ends the struct: 4.
    assert_eq!(
        written(&[small]),
        [n("Thing"), 0x2A, n("Inner"), n("Count"), 0x05, 3, 0, 0]
    );
}

#[test]
fn a_structs_size_counts_objects_as_one_byte() {
    use PropertyType::*;
    // The engine works out a struct's size with its objects and names one
    // byte each, so the size byte of a property whose object takes three
    // isn't in it: the struct says 6 but is 7 long.
    let big = prop("Count", Object, Value::Object(ObjectRef::Export(9000)));
    let property = structure("Thing", "Inner", Value::Struct(vec![big]));
    assert_eq!(
        written(&[property]),
        [
            n("Thing"),
            0x5A,
            n("Inner"),
            6,
            // The nested tag has its size byte, as the engine writes it.
            n("Count"),
            0x55,
            3,
            0x69,
            0x8C,
            1,
            0,
            0
        ]
    );
    // Names too: the nested name is counted as 1 byte, and written as it is.
    let name = prop("Count", Name, Value::Name("Thing".into()));
    let property = structure("Thing", "Inner", Value::Struct(vec![name]));
    assert_eq!(
        written(&[property]),
        [
            n("Thing"),
            0x2A,
            n("Inner"),
            n("Count"),
            0x06,
            n("Thing"),
            0,
            0
        ]
    );
    // Structs in structs: what's two levels down is counted as one byte,
    // and a name is one byte whatever it is.
    let deep = structure(
        "Thing",
        "Inner",
        Value::Struct(vec![structure(
            "Count",
            "Inner",
            Value::Struct(vec![prop("Count", Int, Value::Int(1))]),
        )]),
    );
    let bytes = written(&[deep]);
    assert_eq!(bytes.last(), Some(&0));
    // The inner struct is 4 (its tag) + 7 (its value) + 1 (its `None`).
    assert_eq!(bytes[..3], [n("Thing"), 0x3A, n("Inner")]);
}

#[test]
fn arrays() {
    use PropertyType::*;
    let ints = Value::List(vec![Value::Int(1), Value::Int(2)]);
    // A dynamic array has its length first; a static one doesn't.
    assert_eq!(
        written(&[prop("Items", Array, ints.clone())]),
        [n("Items"), 0x59, 9, 2, 1, 0, 0, 0, 2, 0, 0, 0, 0]
    );
    assert_eq!(
        written(&[prop("Items", FixedArray, ints)]),
        [n("Items"), 0x5F, 8, 1, 0, 0, 0, 2, 0, 0, 0, 0]
    );
    // Bytes of elements of an unknown type, and structs stored as tags.
    assert_eq!(
        written(&[prop(
            "Items",
            Array,
            Value::Array {
                len: 2,
                data: vec![7, 8]
            }
        )]),
        [n("Items"), 0x59, 3, 2, 7, 8, 0]
    );
    let element = vec![prop("Count", Int, Value::Int(1))];
    let structs = Value::StructArray(vec![element.clone(), element]);
    let nested = [n("Count"), 0x22, 1, 0, 0, 0, 0];
    assert_eq!(
        written(&[prop("Items", Array, structs)]),
        [
            vec![n("Items"), 0x59, 15, 2],
            nested.to_vec(),
            nested.to_vec(),
            vec![0]
        ]
        .concat()
    );
}

#[test]
fn elements_of_every_kind() {
    use PropertyType::*;
    let elements = vec![
        Value::Byte(9),
        Value::Int(1),
        Value::Float(1.0),
        Value::Object(ObjectRef::Export(2)),
        Value::Name("Thing".into()),
        Value::Str("a".into()),
        Value::Delegate {
            object: ObjectRef::Null,
            function: "Thing".into(),
        },
        Value::Bool(true),
        Value::Bool(false),
        Value::Vector {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        Value::Rotator {
            pitch: 0,
            yaw: 0,
            roll: 0,
        },
        Value::Color {
            r: 1,
            g: 2,
            b: 3,
            a: 4,
        },
        Value::Struct(vec![prop("Count", Byte, Value::Byte(1))]),
        Value::List(vec![Value::Byte(1)]),
        Value::Array {
            len: 1,
            data: vec![5],
        },
        Value::StructArray(vec![vec![prop("Count", Byte, Value::Byte(1))]]),
        Value::Raw(vec![1, 2, 3]),
    ];
    let bytes = written(&[prop("Items", Array, Value::List(elements))]);
    // Each, written as it is on its own, one after the other.
    let mut expected = vec![17u8];
    expected.extend([9, 1, 0, 0, 0, 0, 0, 0x80, 0x3F, 3, n("Thing"), 2, b'a', 0]);
    expected.extend([0, n("Thing"), 1, 0]);
    expected.extend([0; 12]);
    expected.extend([0; 12]);
    expected.extend([3, 2, 1, 4]);
    // A struct: its tags; a static array: its elements, with no length; a
    // dynamic array: its length and bytes; an array of structs.
    expected.extend([n("Count"), 0x01, 1, 0]);
    expected.extend([1]);
    expected.extend([1, 5]);
    expected.extend([1, n("Count"), 0x01, 1, 0]);
    expected.extend([1, 2, 3]);
    // The tag: name, info, size, then the value, and the `None`.
    assert_eq!(bytes[0], n("Items"));
    assert_eq!(bytes[1], 0x59);
    assert_eq!(bytes[2] as usize, expected.len());
    assert_eq!(&bytes[3..3 + expected.len()], &expected[..]);
    assert_eq!(bytes.len(), 3 + expected.len() + 1);
}

#[test]
fn names_come_from_the_package_in_any_case() {
    let lower = prop("count", PropertyType::Int, Value::Int(0));
    assert_eq!(written(&[lower])[0], n("Count"));
    struct Counter(Vec<String>);
    impl Names for Counter {
        fn index(&mut self, name: &str) -> Result<i32> {
            self.0.push(name.to_string());
            Ok(self.0.len() as i32)
        }
    }
    let mut names = Counter(Vec::new());
    let struct_value = Value::Struct(vec![prop("Label", PropertyType::Int, Value::Int(0))]);
    let bytes = write_properties(&[structure("Count", "Inner", struct_value)], &mut names).unwrap();
    // Names are asked for in the order they're written, and not for the
    // counting archives' copies.
    assert!(names.0.contains(&"Label".to_string()));
    assert!(names.0.contains(&"None".to_string()));
    assert_eq!(names.0.iter().filter(|n| *n == "Label").count(), 2);
    assert!(!bytes.is_empty());
    let _ = index(0);
}

#[test]
fn problems_are_errors() {
    use PropertyType::*;
    // A name that isn't in the package.
    let message = error(&[prop("Absent", Int, Value::Int(0))]);
    assert!(message.contains("Absent"), "{}", message);
    let message = error(&[prop("Count", Name, Value::Name("Absent".into()))]);
    assert!(message.contains("Absent"), "{}", message);
    // A value that isn't its type's.
    let message = error(&[prop("Count", Int, Value::Str("x".into()))]);
    assert!(message.contains("IntProperty"), "{}", message);
    let message = error(&[prop("Count", Bool, Value::Int(1))]);
    assert!(message.contains("BoolProperty"), "{}", message);
    // A struct with no name.
    let message = error(&[prop("Count", Struct, Value::Struct(Vec::new()))]);
    assert!(message.contains("no struct name"), "{}", message);
    // The first problem is the one reported.
    let message = error(&[
        prop("Count", Int, Value::Str("x".into())),
        prop("Absent", Int, Value::Int(0)),
    ]);
    assert!(message.contains("IntProperty"), "{}", message);
}

#[test]
fn types_have_the_ids_they_are_read_from() {
    use PropertyType::*;
    for kind in [
        Byte, Int, Bool, Float, Object, Name, Delegate, Class, Array, Struct, Vector, Rotator, Str,
        Map, FixedArray, Unknown,
    ] {
        assert_eq!(PropertyType::from_id(kind.id()), kind);
    }
}

#[test]
fn written_properties_read_back() {
    use PropertyType::*;
    let package = package();
    let properties = [
        prop("Count", Int, Value::Int(7)),
        prop("Label", Str, Value::Str("hi".into())),
    ];
    // `Names` for a name the package has; the labels are in `NAMES`.
    let bytes = write_properties(&properties, &mut &package).unwrap();
    let read: Vec<_> = package
        .properties_in(&bytes, 0)
        .collect::<Result<_>>()
        .unwrap();
    assert_eq!(read.len(), 2);
    assert_eq!(read[0].value, Value::Int(7));
    assert_eq!(read[1].value, Value::Str("hi".into()));
    // With a class's declarations (none are found for this export).
    let packages = usagi_pkg::Packages::new(Vec::new());
    let package = std::sync::Arc::new(package);
    let again: Vec<_> = packages
        .properties_in(&package, 0, &bytes, 0)
        .collect::<Result<_>>()
        .unwrap();
    assert_eq!(again.len(), 2);
}
