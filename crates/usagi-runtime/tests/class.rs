//! Classes' metadata, properties' metadata in their layouts, and the index
//! of which classes extend which.

/// The package builder `usagi-pkg`'s tests use.
#[path = "../../usagi-pkg/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::sync::Arc;

use common::builder::*;
use tempfile::TempDir;
use usagi_pkg::archive::{FString, NameRef};
use usagi_pkg::{Class, ObjectRef, Packages, PropertyDecl, PropertyKind, SearchPath, State};
use usagi_runtime::{
    CLASS_ABSTRACT, CLASS_CONFIG, CLASS_PER_OBJECT_CONFIG, CLASS_PLACEABLE, CPF_EDIT, ClassIndex,
    ClassInfo, ClassSource, CompiledClasses, Type,
};

/// `RF_Native`.
const RF_NATIVE: u32 = 0x0400_0000;
/// `CPF_CommentString`.
const CPF_COMMENT_STRING: u32 = 0x0200_0000;

/// What a class's data says beyond its superclass and first field.
#[derive(Default)]
struct ClassData<'a> {
    flags: u32,
    within: i32,
    config: &'a str,
    hidden: &'a [&'a str],
}

/// Sets a class's data: its superclass, first property, what else it says,
/// and no defaults.
fn set_class(b: &mut Builder, export: i32, super_class: i32, children: i32, data: ClassData) {
    let name = b.names[b.exports[export as usize - 1].object_name as usize].clone();
    let structure = b.structure(&name, super_class, children);
    let config_name = NameRef(b.name(data.config));
    let hide_categories = data.hidden.iter().map(|h| NameRef(b.name(h))).collect();
    let mut bytes = b.saved(Class {
        state: State {
            structure,
            ..State::default()
        },
        flags: data.flags,
        within: Some(ob(data.within)),
        config_name: Some(config_name),
        hide_categories: Some(hide_categories),
        ..Class::default()
    });
    // The `None` that ends its (no) defaults.
    bytes.push(0);
    b.set_data(export, bytes);
}

/// A property declaration with a category and flags, and a comment if
/// there's one, followed by `next`.
fn declare(
    b: &mut Builder,
    outer: i32,
    name: &str,
    kind: PropertyKind,
    category: &str,
    comment: Option<&str>,
    next: i32,
) -> i32 {
    let mut flags = CPF_EDIT;
    let comment = comment.map(|text| {
        flags |= CPF_COMMENT_STRING;
        FString::Latin1([text.as_bytes(), &[0]].concat())
    });
    let decl = PropertyDecl {
        field: usagi_pkg::Field {
            super_field: ObjectRef::Null,
            next: ob(next),
        },
        array_dim: 1,
        flags,
        category: NameRef(b.name(category)),
        comment,
        kind,
        ..PropertyDecl::default()
    };
    b.property_decl(outer, name, decl)
}

/// `Core.u` with `Object`; `Engine.u` with `Actor`, `Material`, `Light` and
/// a class that can't be read; `Loops.u` with two classes that extend each
/// other; and `Extra.utx`, which isn't a script package but has a class.
fn game(dir: &Path) {
    let mut b = Builder::new();
    let object = b.export(0, 0, "Object");
    set_class(&mut b, object, 0, 0, ClassData::default());
    b.set_flags(object, PUBLIC | RF_NATIVE);
    b.write(dir, "Core.u");

    let mut b = Builder::new();
    let core = b.package("Core");
    let object = b.import("Core", "Class", core, "Object");
    let class_class = b.core_class("Class");
    let actor = b.export(0, 0, "Actor");
    let material = b.export(0, 0, "Material");
    let light = b.export(0, 0, "Light");
    let broken = b.export(0, 0, "Broken");
    // class Actor: `var(Display) Material Skin; // The skin`, and
    // `var() class<Actor> Spawns;`.
    let spawns = declare(
        &mut b,
        actor,
        "Spawns",
        PropertyKind::Class {
            class: ob(class_class),
            meta_class: ob(actor),
        },
        "Actor",
        None,
        0,
    );
    let skin = declare(
        &mut b,
        actor,
        "Skin",
        PropertyKind::Object {
            class: ob(material),
        },
        "Display",
        Some("The skin"),
        spawns,
    );
    let brightness = declare(
        &mut b,
        light,
        "Brightness",
        PropertyKind::Byte {
            enumeration: ObjectRef::Null,
        },
        "Lighting",
        None,
        0,
    );
    set_class(
        &mut b,
        actor,
        object,
        skin,
        ClassData {
            flags: CLASS_ABSTRACT | CLASS_CONFIG,
            within: 0,
            config: "System",
            hidden: &["Movement", "Collision"],
        },
    );
    b.set_flags(actor, PUBLIC | RF_NATIVE);
    set_class(&mut b, material, object, 0, ClassData::default());
    set_class(
        &mut b,
        light,
        actor,
        brightness,
        ClassData {
            flags: CLASS_PLACEABLE | CLASS_PER_OBJECT_CONFIG,
            within: actor,
            config: "User",
            hidden: &[],
        },
    );
    b.set_data(broken, vec![0]);
    b.write(dir, "Engine.u");

    let mut b = Builder::new();
    let a = b.export(0, 0, "LoopA");
    let z = b.export(0, 0, "LoopB");
    set_class(&mut b, a, z, 0, ClassData::default());
    set_class(&mut b, z, a, 0, ClassData::default());
    b.write(dir, "Loops.u");

    let mut b = Builder::new();
    let hidden = b.export(0, 0, "Hidden");
    set_class(&mut b, hidden, 0, 0, ClassData::default());
    b.write(dir, "Extra.utx");
}

fn setup() -> (TempDir, CompiledClasses) {
    let dir = TempDir::new().unwrap();
    game(dir.path());
    let packages = Packages::new(vec![
        SearchPath::from_pattern(dir.path(), "*.u"),
        SearchPath::from_pattern(dir.path(), "*.utx"),
    ]);
    (dir, CompiledClasses::new(Arc::new(packages)))
}

#[test]
fn classes_are_found_by_path() {
    let (_dir, classes) = setup();
    let light = classes.find_class("engine.LIGHT").unwrap();
    assert_eq!(light.package.name, "Engine");
    for path in ["Light", "Nowhere.Light", "Engine.Nothing", "Engine.Skin"] {
        assert!(classes.find_class(path).is_none(), "{}", path);
    }
}

#[test]
fn what_a_class_is() {
    let (_dir, classes) = setup();
    let info = |path: &str| classes.class_info(&classes.find_class(path).unwrap());
    let actor = info("Engine.Actor").unwrap();
    assert_eq!(
        actor,
        ClassInfo {
            path: "Engine.Actor".to_string(),
            superclass: Some("Core.Object".to_string()),
            flags: CLASS_ABSTRACT | CLASS_CONFIG,
            native: true,
            within: None,
            config_name: Some("System".to_string()),
            hidden_categories: vec!["Movement".to_string(), "Collision".to_string()],
        }
    );
    assert!(actor.is_abstract() && actor.is_config());
    assert!(!actor.is_placeable() && !actor.is_per_object_config());
    let light = info("Engine.Light").unwrap();
    assert_eq!(light.superclass.as_deref(), Some("Engine.Actor"));
    assert_eq!(light.within.as_deref(), Some("Engine.Actor"));
    assert_eq!(light.config_name.as_deref(), Some("User"));
    assert!(!light.native);
    assert!(light.is_placeable() && light.is_per_object_config());
    assert!(!light.is_abstract() && !light.is_config());
    assert_eq!(info("Core.Object").unwrap().superclass, None);
    assert!(info("Engine.Broken").is_err());
}

#[test]
fn properties_say_where_they_come_from() {
    let (_dir, classes) = setup();
    let layout = classes
        .layout(&classes.find_class("Engine.Light").unwrap())
        .unwrap();
    let names: Vec<&str> = layout
        .properties()
        .iter()
        .map(|p| p.name.as_str())
        .collect();
    // Its own, then its superclass's.
    assert_eq!(names, ["Brightness", "Skin", "Spawns"]);
    let property = |name: &str| &layout.properties()[layout.find(name).unwrap()];

    let brightness = property("Brightness");
    assert_eq!(brightness.declared_by.as_deref(), Some("Engine.Light"));
    assert_eq!(brightness.category.as_deref(), Some("Lighting"));
    assert_eq!(brightness.comment, None);
    assert!(brightness.is_editable());

    let skin = property("Skin");
    assert_eq!(skin.declared_by.as_deref(), Some("Engine.Actor"));
    assert_eq!(skin.category.as_deref(), Some("Display"));
    assert_eq!(skin.comment.as_deref(), Some("The skin"));
    assert_eq!(
        skin.ty,
        Type::Object {
            class: Some("Engine.Material".to_string()),
            meta_class: None,
        }
    );
    assert_eq!(
        property("Spawns").ty,
        Type::Object {
            class: Some("Core.Class".to_string()),
            meta_class: Some("Engine.Actor".to_string()),
        }
    );
}

#[test]
fn the_class_index() {
    let (_dir, classes) = setup();
    let packages = classes.packages();
    let index = ClassIndex::build(packages, ["Core", "Engine", "engine", "Missing", "Loops"]);
    let paths: Vec<&str> = index.classes().iter().map(|c| c.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "Core.Object",
            "Engine.Actor",
            "Engine.Material",
            "Engine.Light",
            "Engine.Broken",
            "Loops.LoopA",
            "Loops.LoopB",
        ]
    );
    assert_eq!(index.errors().len(), 2);
    assert!(index.errors()[0].starts_with("Class'Engine.Broken' can't be read"));
    assert_eq!(index.errors()[1], "Missing can't be found or read");

    let find = |path: &str| index.find(path).unwrap();
    let path = |i: usize| index.classes()[i].path.as_str();
    let paths = |classes: &[usize]| classes.iter().map(|&i| path(i)).collect::<Vec<_>>();
    assert_eq!(
        paths(index.subclasses(find("core.object"))),
        ["Engine.Actor", "Engine.Material"]
    );
    assert_eq!(
        paths(index.subclasses(find("Engine.Actor"))),
        ["Engine.Light"]
    );
    assert!(index.subclasses(find("Engine.Light")).is_empty());
    // A class that can't be read is a root, as is one with no superclass.
    assert_eq!(paths(&index.roots()), ["Core.Object", "Engine.Broken"]);
    assert_eq!(index.find("Engine.Nothing"), None);

    assert!(index.is_a(find("Engine.Light"), find("Core.Object")));
    assert!(index.is_a(find("Engine.Light"), find("Engine.Light")));
    assert!(!index.is_a(find("Engine.Material"), find("Engine.Actor")));
    // Superclasses that loop.
    assert!(!index.is_a(find("Loops.LoopA"), find("Core.Object")));
    assert!(index.is_a(find("Loops.LoopA"), find("Loops.LoopB")));
}

#[test]
fn the_index_of_script_packages() {
    let (_dir, classes) = setup();
    let index = ClassIndex::of_scripts(classes.packages());
    // `Extra.utx` isn't a script package.
    assert!(index.find("Extra.Hidden").is_none());
    assert!(index.find("Loops.LoopA").is_some());
    assert_eq!(index.classes().len(), 7);
}

#[test]
fn the_names_of_every_class() {
    let (_dir, classes) = setup();
    let names = usagi_runtime::class_names(classes.packages());
    // Those of script packages, and those the engine declares in C++ alone.
    assert!(names.contains("loopa") && names.contains("staticmesh"));
    assert!(!names.contains("hidden"));
}

#[test]
fn functions_are_found_from_the_classes_packages() {
    let dir = TempDir::new().unwrap();
    let mut b = Builder::new();
    let base = b.export(0, 0, "Base");
    let param = b.property(base, "A", PropertyKind::Int, 1, 0x80, 0);
    let tick = b.function(base, "Tick", "Tick", param, 0, 0, 0, 0);
    let idle = b.state(base, "Idle", tick, 0);
    let plus = b.function(base, "Add_IntInt", "+", param, idle, 0x1000, 146, 20);
    set_class(&mut b, base, 0, plus, ClassData::default());
    b.write(dir.path(), "Fn.u");
    let classes = CompiledClasses::new(Arc::new(Packages::new(vec![SearchPath::from_pattern(
        dir.path(),
        "*.u",
    )])));
    let base = classes.find_class("Fn.Base").unwrap();
    let found = classes.find_functions(&base, "+").unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].native, 146);
    assert_eq!(found[0].operator_precedence, 20);
    let found = classes.find_state_functions(&base, "Idle", "Tick").unwrap();
    assert_eq!(found[0].arguments().count(), 1);
}
