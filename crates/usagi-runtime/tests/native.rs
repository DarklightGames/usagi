//! Classes the engine declares in C++ alone: their layouts and defaults
//! from `usagi-pkg`'s table, and their objects' tags.

/// The package builder `usagi-pkg`'s tests use.
#[path = "../../usagi-pkg/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::sync::Arc;

use common::builder::*;
use common::index;
use tempfile::TempDir;
use usagi_pkg::{Packages, PropertyKind, Scope, SearchPath, native_class};
use usagi_runtime::{ClassSource, CompiledClasses, Defaults, ObjectPath, Type, Value};

/// `Core.u`: class `Object`, with an int `ObjectFlags` whose default is 7.
fn core(dir: &Path) {
    let mut b = Builder::new();
    let object = b.export(0, 0, "Object");
    let flags = b.property(object, "ObjectFlags", PropertyKind::Int, 1, 0, 0);
    let defaults = b.simple("ObjectFlags", INT, &ints(&[7]));
    b.set_class(object, 0, flags, defaults);
    b.write(dir, "Core.u");
}

/// `Meshes.u`: a static mesh `Crate`, which doesn't collide with its box,
/// with a material.
fn meshes(dir: &Path) {
    let mut b = Builder::new();
    let engine = b.package("Engine");
    let static_mesh = b.import("Core", "Class", engine, "StaticMesh");
    let texture = b.import("Core", "Class", engine, "Texture");
    let brick = b.export(texture, 0, "Brick");
    let crate_mesh = b.export(static_mesh, 0, "Crate");
    let mut tags = b.prop("UseSimpleBoxCollision", BOOL, None, None, &[], 0);
    let mut element = b.simple("Material", OBJECT, &index(brick));
    element.extend(b.prop("EnableCollision", BOOL | 0x80, None, None, &[], 0));
    element.push(0);
    let materials = [index(1), element].concat();
    tags.extend(b.simple("Materials", ARRAY, &materials));
    tags.push(0);
    b.set_data(crate_mesh, tags);
    b.write(dir, "Meshes.u");
}

fn classes(dir: &Path) -> Arc<CompiledClasses> {
    let packages = Packages::new(vec![SearchPath::from_pattern(dir, "*.u")]);
    Arc::new(CompiledClasses::new(Arc::new(packages)))
}

#[test]
fn a_native_class_s_layout_and_defaults() {
    let dir = TempDir::new().unwrap();
    core(dir.path());
    meshes(dir.path());
    let classes = classes(dir.path());
    let defaults = Defaults::new(Arc::clone(&classes));
    let static_mesh = native_class("Engine.StaticMesh").unwrap();
    // Its own properties, then Core.Object's, through Engine.Primitive.
    let layout = classes.native_layout(&static_mesh).unwrap();
    let names: Vec<_> = layout
        .properties()
        .iter()
        .map(|p| p.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "Materials",
            "UseVertexColor",
            "UseSimpleKarmaCollision",
            "UseSimpleBoxCollision",
            "UseSimpleLineCollision",
            "ObjectFlags",
        ]
    );
    let materials = &layout.properties()[0];
    assert!(materials.is_editable());
    assert_eq!(materials.declared_by.as_deref(), Some("Engine.StaticMesh"));
    let Type::Array(inner) = &materials.ty else {
        panic!("{:?}", materials.ty);
    };
    let Type::Struct(material) = &**inner else {
        panic!("{:?}", inner);
    };
    assert_eq!(material.name(), "StaticMeshMaterial");
    // Kept: the same layout again.
    assert!(Arc::ptr_eq(
        &classes.native_layout(&static_mesh).unwrap(),
        &layout
    ));
    // Its defaults: Core.Object's, with its constructor's.
    let meshes = classes.packages().get("Meshes").unwrap();
    let values = classes
        .native_defaults(&defaults, &meshes, &static_mesh)
        .unwrap();
    assert_eq!(
        values.find("UseSimpleBoxCollision", 0),
        Some(&Value::Bool(true))
    );
    assert_eq!(
        values.find("UseSimpleKarmaCollision", 0),
        Some(&Value::Bool(true))
    );
    assert_eq!(values.find("UseVertexColor", 0), Some(&Value::Bool(false)));
    assert_eq!(values.find("ObjectFlags", 0), Some(&Value::Int(7)));
    // The object's tags on top.
    let mut object = (*values).clone();
    let crate_mesh = Scope {
        package: Arc::clone(&meshes),
        export: 1,
    };
    classes.apply(&crate_mesh, &mut object).unwrap();
    assert_eq!(
        object.find("UseSimpleBoxCollision", 0),
        Some(&Value::Bool(false))
    );
    let Some(Value::Array(elements)) = object.find("Materials", 0) else {
        panic!("{:?}", object.find("Materials", 0));
    };
    let Value::Struct(slots) = &elements[0] else {
        panic!("{:?}", elements[0]);
    };
    let slot = |name: &str| &slots[material.slot(material.find(name).unwrap(), 0).unwrap()];
    assert_eq!(slot("EnableCollision"), &Value::Bool(true));
    assert_eq!(
        slot("Material"),
        &Value::Object(Some(ObjectPath::new("Texture", "Meshes.Brick")))
    );
}

#[test]
fn without_core_object() {
    // Core.Object can't be found, so neither can the layout or defaults.
    let dir = TempDir::new().unwrap();
    meshes(dir.path());
    let classes = classes(dir.path());
    let defaults = Defaults::new(Arc::clone(&classes));
    let static_mesh = native_class("Engine.StaticMesh").unwrap();
    let meshes = classes.packages().get("Meshes").unwrap();
    assert!(classes.native_layout(&static_mesh).is_none());
    assert!(
        classes
            .native_defaults(&defaults, &meshes, &static_mesh)
            .is_none()
    );
    // Core.Object, but its data can't be read.
    let mut b = Builder::new();
    let object = b.export(0, 0, "Object");
    b.set_data(object, vec![1, 2, 3]);
    b.write(dir.path(), "Core.u");
    assert!(
        self::classes(dir.path())
            .native_layout(&static_mesh)
            .is_none()
    );
    // Core.Object's layout, but defaults that end in the middle of a tag.
    let mut b = Builder::new();
    let object = b.export(0, 0, "Object");
    let flags = b.property(object, "ObjectFlags", PropertyKind::Int, 1, 0, 0);
    let mut cut = b.simple("ObjectFlags", INT, &ints(&[7]));
    cut.truncate(3);
    b.set_class(object, 0, flags, cut);
    b.write(dir.path(), "Core.u");
    let classes = self::classes(dir.path());
    let defaults = Defaults::new(Arc::clone(&classes));
    assert!(classes.native_layout(&static_mesh).is_some());
    assert!(
        classes
            .native_defaults(&defaults, &meshes, &static_mesh)
            .is_none()
    );
}
