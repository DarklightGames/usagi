//! Classes declared in C++ alone: their objects' tags read by the table's
//! declarations.

mod common;

use std::path::Path;
use std::sync::Arc;

use common::builder::*;
use common::index;
use tempfile::TempDir;
use usagi_pkg::{
    Lookup, NATIVE_CLASSES, ObjectRef, Packages, PropertyKind, Reading, SearchPath, StructRef,
    Type, Value, native_class,
};

/// `Core.u`: class `Object`, with an int `ObjectFlags`.
fn core(dir: &Path) {
    let mut b = Builder::new();
    let object = b.export(0, 0, "Object");
    let flags = b.property(object, "ObjectFlags", PropertyKind::Int, 1, 0, 0);
    b.set_class(object, 0, flags, Vec::new());
    b.write(dir, "Core.u");
}

/// `Meshes.u` at `licensee`: a static mesh `Crate` (its class, imported
/// from `Engine`, isn't in any package), with two materials; and `Odd`, an
/// object of a class that's nowhere.
fn meshes(dir: &Path, licensee: u32) {
    let mut b = Builder::new();
    b.licensee = licensee;
    let engine = b.package("Engine");
    let static_mesh = b.import("Core", "Class", engine, "StaticMesh");
    let texture = b.import("Core", "Class", engine, "Texture");
    let nothing = b.import("Core", "Class", engine, "Nothing");
    let brick = b.export(texture, 0, "Brick");
    let crate_mesh = b.export(static_mesh, 0, "Crate");
    let odd = b.export(nothing, 0, "Odd");
    let mut tags = Vec::new();
    // `UseSimpleBoxCollision=False`: a bool's value is its tag's array bit.
    tags.extend(b.prop("UseSimpleBoxCollision", BOOL, None, None, &[], 0));
    // The materials: tagged structs, or before licensee 0x1C, in binary,
    // their members in the engine's order.
    let mut element = Vec::new();
    if licensee >= 0x1C {
        element.extend(b.simple("Material", OBJECT, &index(brick)));
        element.extend(b.prop("EnableCollision", BOOL | 0x80, None, None, &[], 0));
        element.push(0);
    } else {
        element.push(1);
        element.extend(index(brick));
    }
    let mut materials = index(2);
    materials.extend(element.clone());
    materials.extend(element);
    tags.extend(b.simple("Materials", ARRAY, &materials));
    // A bool saved as an int, and a property no class declares: the engine
    // skips both.
    tags.extend(b.simple("UseVertexColor", INT, &ints(&[1])));
    tags.extend(b.simple("Stray", INT, &ints(&[2])));
    tags.push(0);
    b.set_data(crate_mesh, tags);
    b.set_data(odd, vec![0]);
    b.write(dir, "Meshes.u");
}

fn packages(dir: &Path) -> Packages {
    Packages::new(vec![SearchPath::from_pattern(dir, "*.u")])
}

fn crate_tags(licensee: u32) -> Vec<usagi_pkg::Property> {
    let dir = TempDir::new().unwrap();
    core(dir.path());
    meshes(dir.path(), licensee);
    let packages = packages(dir.path());
    let package = packages.get("Meshes").unwrap();
    packages
        .properties(&package, 1)
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn a_native_class_s_tags_are_read_by_its_declarations() {
    for licensee in [29, 27] {
        let tags = crate_tags(licensee);
        let reading: Vec<_> = tags.iter().map(|t| (t.name.as_str(), t.reading)).collect();
        assert_eq!(
            reading,
            [
                ("UseSimpleBoxCollision", Reading::Declared),
                ("Materials", Reading::Declared),
                ("UseVertexColor", Reading::Skipped),
                ("Stray", Reading::Skipped),
            ],
            "licensee {}",
            licensee
        );
        assert_eq!(tags[0].value, Value::Bool(false));
        let Value::List(materials) = &tags[1].value else {
            panic!("{:?}", tags[1].value);
        };
        assert_eq!(materials.len(), 2);
        let Value::Struct(members) = &materials[0] else {
            panic!("{:?}", materials[0]);
        };
        let mut members: Vec<_> = members
            .iter()
            .map(|m| (m.name.as_str(), m.value.clone()))
            .collect();
        members.sort_by_key(|(name, _)| *name);
        assert_eq!(
            members,
            [
                ("EnableCollision", Value::Bool(true)),
                ("Material", Value::Object(ObjectRef::Export(0))),
            ],
            "licensee {}",
            licensee
        );
    }
}

#[test]
fn finding_native_classes() {
    let dir = TempDir::new().unwrap();
    core(dir.path());
    meshes(dir.path(), 29);
    let packages = packages(dir.path());
    let meshes = packages.get("Meshes").unwrap();
    // An object's class: in the table, or nowhere.
    let static_mesh = native_class("engine.staticmesh").unwrap();
    assert_eq!(
        packages.class_of(&meshes, 1),
        Some(StructRef::Native(Arc::clone(&static_mesh)))
    );
    assert_eq!(packages.class_of(&meshes, 2), None);
    // Classes by path: a package's first, then the table's.
    assert!(matches!(
        packages.find_class("Core.Object"),
        Some(StructRef::Script(_))
    ));
    assert!(matches!(
        packages.find_class("Engine.Primitive"),
        Some(StructRef::Native(_))
    ));
    for path in ["Engine.Nothing", "Core.Nothing", "Missing.Thing", "Object"] {
        assert_eq!(packages.find_class(path), None, "{}", path);
    }
    // A property through the superclasses: the class's own, Core.Object's
    // (through Engine.Primitive), or none.
    let class = StructRef::Native(Arc::clone(&static_mesh));
    assert!(
        matches!(packages.find_in(&class, "usevertexcolor"), Lookup::Found(d) if d.ty == Type::Bool)
    );
    assert!(matches!(
        packages.find_in(&class, "ObjectFlags"),
        Lookup::Found(_)
    ));
    assert_eq!(packages.find_in(&class, "Stray"), Lookup::Missing);
    // A struct extends nothing.
    let Some(Type::Array(inner)) = static_mesh
        .properties
        .iter()
        .find(|d| d.name == "Materials")
        .map(|d| d.ty.clone())
    else {
        panic!("an array");
    };
    let Type::Struct(name, Some(material)) = *inner else {
        panic!("a struct");
    };
    assert_eq!(name, "StaticMeshMaterial");
    assert_eq!(packages.find_in(&material, "Stray"), Lookup::Missing);
    // Without Core, whether Core.Object declares it can't be told.
    let empty = TempDir::new().unwrap();
    let alone = Packages::new(vec![SearchPath::from_pattern(empty.path(), "*.u")]);
    assert_eq!(alone.find_in(&class, "Stray"), Lookup::Unknown);
}

#[test]
fn the_table() {
    for class in NATIVE_CLASSES.iter() {
        // Each class extends another of the table's, a class a package
        // exports (`Engine.Player`), or Core.Object, so the chain ends.
        let mut path = class.superclass;
        for _ in 0..NATIVE_CLASSES.len() + 1 {
            match path {
                Some("Core.Object" | "Engine.Player" | "Core.Subsystem") => break,
                Some(parent) => path = native_class(parent).expect("in the table").superclass,
                None => panic!("{} extends nothing", class.path),
            }
        }
        assert!(
            matches!(
                path,
                Some("Core.Object" | "Engine.Player" | "Core.Subsystem")
            ),
            "{}",
            class.path
        );
        // Every default is one of its properties.
        for (name, _) in &class.defaults {
            assert!(class.properties.iter().any(|d| d.name == *name), "{}", name);
        }
    }
    let static_mesh = native_class("Engine.StaticMesh").unwrap();
    assert_eq!(static_mesh.name(), "StaticMesh");
    assert_eq!(static_mesh.hide_categories, ["Object"]);
    // Classes scripts name in object literals (`MeshAnimation'Pkg.Anims'`).
    let animation = native_class("Engine.MeshAnimation").unwrap();
    assert_eq!(animation.superclass, Some("Core.Object"));
    let vert_mesh = native_class("engine.vertmesh").unwrap();
    assert_eq!(vert_mesh.superclass, Some("Engine.LodMesh"));
    let connection = native_class("Engine.NetConnection").unwrap();
    assert_eq!(connection.superclass, Some("Engine.Player"));
}
