//! Classes from packages: `CompiledClasses` as a `ClassSource`.

/// The package builder `usagi-pkg`'s tests use.
#[path = "../../usagi-pkg/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::sync::Arc;

use common::builder::*;
use tempfile::TempDir;
use usagi_pkg::archive::NameRef;
use usagi_pkg::{
    Enum, Field, ObjectRef, Package, Packages, PropertyDecl, PropertyKind, Scope, SearchPath,
};
use usagi_runtime::{ClassSource, CompiledClasses, Defaults, Type, Value, text};

/// Sets a struct's or enum's data, with no tagged properties.
fn field_data<T: usagi_pkg::archive::Serialize>(b: &mut Builder, export: i32, value: T) {
    let data = [vec![0], b.saved(value)].concat();
    b.set_data(export, data);
}

/// A struct with these properties (first to last), followed by `next`.
fn structure(b: &mut Builder, export: i32, name: &str, props: &[i32], next: i32) {
    let mut s = b.structure(name, 0, props.first().copied().unwrap_or(0));
    s.field.next = ob(next);
    field_data(b, export, s);
}

/// `Game.u`: class `Base`, with an enum, structs and a property of nearly
/// every type, and its defaults; `Derived`, which extends it; and classes
/// whose defaults can't be worked out.
fn game(dir: &Path) {
    let mut b = Builder::new();
    let base = b.export(0, 0, "Base");
    let enum_class = b.core_class("Enum");
    let struct_class = b.core_class("Struct");
    let mode_enum = b.export(enum_class, base, "EMode");
    let bad_enum = b.export(enum_class, base, "EBad");
    let point = b.export(struct_class, base, "Point");
    let vector = b.export(struct_class, base, "Vector");
    let color = b.export(struct_class, base, "Color");
    // A struct named `Rotator`, which is stored in binary, without `Yaw`.
    let rotator = b.export(struct_class, base, "Rotator");
    let nowhere = b.package("Nowhere");
    let lost = b.import("Core", "Struct", nowhere, "Lost");
    // A struct whose superclass can't be found.
    let shaky = b.export(struct_class, base, "Shaky");

    let y = b.property(point, "Y", PropertyKind::Int, 1, 0, 0);
    let x = b.property(point, "X", PropertyKind::Int, 1, 0, y);
    let vz = b.property(vector, "Z", PropertyKind::Float, 1, 0, 0);
    let vy = b.property(vector, "Y", PropertyKind::Float, 1, 0, vz);
    let vx = b.property(vector, "X", PropertyKind::Float, 1, 0, vy);
    let ca = b.property(
        color,
        "A",
        PropertyKind::Byte {
            enumeration: ObjectRef::Null,
        },
        1,
        0,
        0,
    );
    let cr = b.property(
        color,
        "R",
        PropertyKind::Byte {
            enumeration: ObjectRef::Null,
        },
        1,
        0,
        ca,
    );
    let cg = b.property(
        color,
        "G",
        PropertyKind::Byte {
            enumeration: ObjectRef::Null,
        },
        1,
        0,
        cr,
    );
    let cb = b.property(
        color,
        "B",
        PropertyKind::Byte {
            enumeration: ObjectRef::Null,
        },
        1,
        0,
        cg,
    );
    let pitch = b.property(rotator, "Pitch", PropertyKind::Int, 1, 0, 0);

    let int_inner = b.property(base, "IntsInner", PropertyKind::Int, 1, 0, 0);
    let point_inner = b.property(
        base,
        "PointsInner",
        PropertyKind::Struct {
            structure: ob(point),
        },
        1,
        0,
        0,
    );
    let mode = PropertyKind::Byte {
        enumeration: ob(mode_enum),
    };
    let mut next = 0;
    for (name, kind, dim, flags) in [
        // A dynamic array with no elements to hold it (`ArrayDim` 0).
        (
            "Empty",
            PropertyKind::Array {
                inner: ob(int_inner),
            },
            0,
            0,
        ),
        (
            "ShakyOne",
            PropertyKind::Struct {
                structure: ob(shaky),
            },
            1,
            0,
        ),
        ("Hidden", PropertyKind::Int, 1, CPF_TRANSIENT),
        (
            "Broken",
            PropertyKind::Array {
                inner: ObjectRef::Null,
            },
            1,
            0,
        ),
        (
            "Lost",
            PropertyKind::Struct {
                structure: ob(lost),
            },
            1,
            0,
        ),
        (
            "Fixed",
            PropertyKind::FixedArray {
                inner: ob(int_inner),
                count: 2,
            },
            1,
            0,
        ),
        (
            "Rot",
            PropertyKind::Struct {
                structure: ob(rotator),
            },
            1,
            0,
        ),
        (
            "Tint",
            PropertyKind::Struct {
                structure: ob(color),
            },
            1,
            0,
        ),
        (
            "Where",
            PropertyKind::Struct {
                structure: ob(vector),
            },
            1,
            0,
        ),
        (
            "Pos",
            PropertyKind::Struct {
                structure: ob(point),
            },
            1,
            0,
        ),
        (
            "Points",
            PropertyKind::Array {
                inner: ob(point_inner),
            },
            1,
            0,
        ),
        (
            "Ints",
            PropertyKind::Array {
                inner: ob(int_inner),
            },
            1,
            0,
        ),
        (
            "Table",
            PropertyKind::Map {
                key: ObjectRef::Null,
                value: ObjectRef::Null,
            },
            1,
            0,
        ),
        ("Ptr", PropertyKind::Pointer, 1, 0),
        (
            "OnHit",
            PropertyKind::Delegate {
                function: ObjectRef::Null,
            },
            1,
            0,
        ),
        ("Text", PropertyKind::Str, 1, 0),
        ("Label", PropertyKind::Name, 1, 0),
        ("Ref", PropertyKind::Object { class: ob(base) }, 1, 0),
        ("Speed", PropertyKind::Float, 1, 0),
        ("Flag", PropertyKind::Bool, 1, 0),
        (
            "Plain",
            PropertyKind::Byte {
                enumeration: ObjectRef::Null,
            },
            1,
            0,
        ),
        (
            "Odd",
            PropertyKind::Byte {
                enumeration: ob(bad_enum),
            },
            1,
            0,
        ),
        ("ModeToo", mode.clone(), 1, 0),
        ("Mode", mode, 1, 0),
    ] {
        next = b.property(base, name, kind, dim, flags, next);
    }
    // `Count` is in a category.
    let stats = NameRef(b.name("Stats"));
    let count = b.property_decl(
        base,
        "Count",
        PropertyDecl {
            field: Field {
                super_field: ObjectRef::Null,
                next: ob(next),
            },
            array_dim: 2,
            category: stats,
            kind: PropertyKind::Int,
            ..PropertyDecl::default()
        },
    );

    let names = vec![NameRef(b.name("Off")), NameRef(b.name("On"))];
    field_data(
        &mut b,
        mode_enum,
        Enum {
            field: Field {
                super_field: ObjectRef::Null,
                next: ob(bad_enum),
            },
            names,
        },
    );
    // An enum cut short.
    let mut data = vec![0];
    data.extend(b.saved(Field {
        super_field: ObjectRef::Null,
        next: ob(point),
    }));
    data.push(5);
    b.set_data(bad_enum, data);
    structure(&mut b, point, "Point", &[x], vector);
    structure(&mut b, vector, "Vector", &[vx], color);
    structure(&mut b, color, "Color", &[cb], rotator);
    structure(&mut b, rotator, "Rotator", &[pitch], shaky);
    let mut s = b.structure("Shaky", lost, 0);
    s.field.next = ob(count);
    field_data(&mut b, shaky, s);

    let mut defaults = b.prop("Count", INT, None, Some(1), &ints(&[5]), 4);
    defaults.extend(b.simple("Mode", BYTE, &[1]));
    defaults.extend(b.simple("ModeToo", BYTE, &[1]));
    defaults.extend(b.simple("Odd", BYTE, &[1]));
    defaults.extend(b.simple("Plain", BYTE, &[7]));
    defaults.extend(common::index(b.name("Flag")));
    defaults.extend([BOOL | 0x50 | 0x80, 0]);
    defaults.extend(b.simple("Speed", FLOAT, &floats(&[1.5])));
    defaults.extend(b.simple("Ref", OBJECT, &[1]));
    let label = common::index(b.name("Label"));
    defaults.extend(b.simple("Label", NAME, &label));
    defaults.extend(b.simple("Text", STR, &[3, b'h', b'i', 0]));
    let on_hit = [vec![1], common::index(b.name("Go"))].concat();
    defaults.extend(b.simple("OnHit", DELEGATE, &on_hit));
    defaults.extend(b.prop("Table", MAP, None, None, &[], 0));
    defaults.extend(b.simple("Ints", ARRAY, &[vec![2], ints(&[1, 2])].concat()));
    let px = b.simple("X", INT, &ints(&[3]));
    let points = [vec![1], px.clone(), vec![0]].concat();
    defaults.extend(b.simple("Points", ARRAY, &points));
    let pos = [px, vec![0]].concat();
    defaults.extend(b.prop("Pos", STRUCT, Some("Point"), None, &pos, pos.len()));
    defaults.extend(b.prop(
        "Where",
        STRUCT,
        Some("Vector"),
        None,
        &floats(&[1.0, 2.0, 3.0]),
        12,
    ));
    defaults.extend(b.prop("Tint", STRUCT, Some("Color"), None, &[1, 2, 3, 4], 4));
    defaults.extend(b.prop("Rot", STRUCT, Some("Rotator"), None, &ints(&[1, 2, 3]), 12));
    defaults.extend(b.simple("Fixed", FIXED_ARRAY, &ints(&[4, 5])));
    let lost_value = [b.simple("Count", INT, &ints(&[9])), vec![0]].concat();
    defaults.extend(b.prop(
        "Lost",
        STRUCT,
        Some("Lost"),
        None,
        &lost_value,
        lost_value.len(),
    ));
    defaults.extend(b.simple("Hidden", INT, &ints(&[1])));
    defaults.extend(b.simple("Broken", ARRAY, &[1, 1]));
    defaults.extend(b.simple("Nope", INT, &ints(&[1])));
    b.set_class(base, 0, mode_enum, defaults);

    // Derived: `Count` and an element of `Ints` saved as an old package's
    // static array, which grows the array.
    let mut defaults = b.simple("Count", INT, &ints(&[9]));
    defaults.extend(b.prop("Ints", INT, None, Some(3), &ints(&[4]), 4));
    defaults.extend(b.prop("Ints", INT, None, Some(1), &ints(&[8]), 4));
    defaults.extend(b.prop("Empty", INT, None, Some(0), &ints(&[1]), 4));
    defaults.extend(b.simple("Ref", OBJECT, &[0]));
    b.class("Derived", base, 0, defaults);

    // Defaults cut short.
    let cut = b.export(0, 0, "Cut");
    b.set_class(cut, base, 0, Vec::new());
    let mut data = b.data[cut as usize - 1].clone();
    data.pop();
    data.extend(common::index(b.name("Count")));
    b.set_data(cut, data);
    // A class cut short.
    let short = b.export(0, 0, "Short");
    b.set_data(short, vec![0, 0]);
    // A property cut short among its fields.
    let bad = b.property(base, "Bad", PropertyKind::Int, 1, 0, 0);
    b.set_data(bad, vec![0, 0]);
    let bad_layout = b.class("BadLayout", base, bad, Vec::new());
    // A class whose superclass's layout can't be read.
    b.class("UnderBad", bad_layout, 0, Vec::new());
    // A superclass that can't be found.
    let gone = b.import("Core", "Class", nowhere, "Gone");
    b.class("Orphan", gone, 0, Vec::new());
    b.write(dir, "Game.u");
}

fn setup() -> (TempDir, CompiledClasses, Arc<Package>) {
    let dir = TempDir::new().unwrap();
    game(dir.path());
    let packages = Packages::new(vec![SearchPath::from_pattern(dir.path(), "*.u")]);
    let package = packages.get("Game").unwrap();
    (dir, CompiledClasses::new(Arc::new(packages)), package)
}

fn class(package: &Arc<Package>, name: &str) -> Scope {
    let export = (0..package.exports().len())
        .find(|&i| {
            package.exports()[i].class == ObjectRef::Null
                && package.name(package.exports()[i].object_name) == name
        })
        .unwrap();
    Scope {
        package: Arc::clone(package),
        export,
    }
}

#[test]
fn a_class_with_no_superclass() {
    let (_dir, packages, package) = setup();
    let defaults = Defaults::new(&packages);
    let base = class(&package, "Base");
    let (values, parent) = defaults.with_parent(&base).unwrap();
    assert!(parent.is_none());
    assert_eq!(values.layout().name(), "Base");
    assert_eq!(
        text::export_properties(&values, None),
        [
            "Count(1)=5",
            "Mode=On",
            "ModeToo=On",
            // An enum that can't be read leaves its bytes as numbers.
            "Odd=1",
            "Plain=7",
            "Flag=True",
            "Speed=1.500000",
            "Ref=Class'Game.Base'",
            // Names are quoted, as UnrealEd exports them.
            "Label=\"Label\"",
            "Text=\"hi\"",
            // A map, which is always the same, isn't exported.
            "OnHit=Base.Go",
            "Ints(0)=1",
            "Ints(1)=2",
            "Points(0)=(X=3)",
            "Pos=(X=3)",
            "Where=(X=1.000000,Y=2.000000,Z=3.000000)",
            "Tint=(B=1,G=2,R=3,A=4)",
            // A binary struct its declaration doesn't fit; a type that's
            // gone; a struct that can't be found; an array of a type that
            // can't be read.
            "Rot=<unknown>",
            "Fixed=<unknown>",
            "Lost=<unknown>",
            "Broken=<unknown>",
            "ShakyOne=<unknown>",
        ]
    );
    let layout = values.layout();
    let shaky = &layout.properties()[layout.find("ShakyOne").unwrap()];
    assert_eq!(shaky.ty, Type::Unknown);
    // The transient property, and one that isn't declared, are skipped.
    assert_eq!(values.find("Hidden", 0), Some(&Value::Int(0)));
    let layout = values.layout();
    let count = &layout.properties()[layout.find("Count").unwrap()];
    assert!(count.has_category());
    assert!(!layout.properties()[layout.find("Mode").unwrap()].has_category());
    let Type::Byte(Some(mode)) = &layout.properties()[layout.find("Mode").unwrap()].ty else {
        panic!("Mode is an enum");
    };
    assert_eq!(mode.name, "EMode");
    assert_eq!(
        layout.properties()[layout.find("Odd").unwrap()].ty,
        Type::Byte(None)
    );
}

#[test]
fn a_subclass_changes_its_superclass_defaults() {
    let (_dir, packages, package) = setup();
    let defaults = Defaults::new(&packages);
    let derived = class(&package, "Derived");
    assert_eq!(
        packages.parent(&derived),
        Some(Some(class(&package, "Base")))
    );
    let (values, parent) = defaults.with_parent(&derived).unwrap();
    assert_eq!(
        text::export_properties(&values, parent.as_deref()),
        [
            "Count(0)=9",
            "Ref=None",
            // The engine exports the elements that differ from the parent's,
            // or from zero: `Ints(2)` is a zero the old element added.
            "Ints(1)=8",
            "Ints(3)=4",
            // Unknown values may differ.
            "Rot=<unknown>",
            "Fixed=<unknown>",
            "Lost=<unknown>",
            "Broken=<unknown>",
            "ShakyOne=<unknown>",
        ]
    );
    let Some(Value::Array(ints)) = values.find("Ints", 0) else {
        panic!("Ints is an array");
    };
    assert_eq!(
        ints,
        &[Value::Int(1), Value::Int(8), Value::Int(0), Value::Int(4)]
    );
    // What it's known to change is what's stored.
    let changed: Vec<String> = values
        .changes(parent.as_deref())
        .iter()
        .filter(|c| c.known)
        .map(|c| values.layout().properties()[c.property].name.clone())
        .collect();
    assert_eq!(changed, ["Count", "Ref", "Ints"]);
}

#[test]
fn defaults_that_cant_be_worked_out() {
    let (_dir, packages, package) = setup();
    let defaults = Defaults::new(&packages);
    for name in ["Cut", "BadLayout", "UnderBad", "Orphan"] {
        assert!(defaults.of(&class(&package, name)).is_none(), "{}", name);
    }
    assert_eq!(packages.parent(&class(&package, "Orphan")), None);
    assert!(packages.layout(&class(&package, "BadLayout")).is_none());
    assert!(packages.layout(&class(&package, "UnderBad")).is_none());
    // A class that can't be read has no defaults to apply.
    let short = class(&package, "Short");
    let base = packages.layout(&class(&package, "Base")).unwrap();
    let mut values = usagi_runtime::Values::zero(base);
    assert_eq!(packages.apply(&short, &mut values), None);
    // Asked again, from the cache.
    assert!(packages.layout(&class(&package, "BadLayout")).is_none());
}
