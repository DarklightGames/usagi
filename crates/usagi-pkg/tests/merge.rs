//! Putting one package's objects in another (`PackageEditor::merge`), as
//! `#exec OBJ LOAD FILE=... PACKAGE=...` does.

mod common;

use std::path::Path;
use std::sync::{Arc, Mutex};

use common::builder::*;
use common::index;
use tempfile::TempDir;
use usagi_pkg::archive::{LazyArray, NameRef, SaveHooks, Saver, Serialize};
use usagi_pkg::{
    ObjectFlags, ObjectRef, Package, PackageEditor, Packages, PropertyKind, Reorder, SearchPath,
    Sound, Value,
};

/// `RF_HasStack` (`Core/Inc/UnObjBas.h`).
const RF_HAS_STACK: u32 = 0x0200_0000;

/// `Kinds.u`: class `Thing`, with an array of objects `Items`, a struct
/// `Pair` (an object `Ref`), an array of them `Pairs`, and a map `Lookup`.
fn kinds(dir: &Path) {
    let mut b = Builder::new();
    let thing = b.export(0, 0, "Thing");
    let struct_class = b.core_class("Struct");
    let pair = b.export(struct_class, thing, "Pair");
    let object = PropertyKind::Object {
        class: ObjectRef::Null,
    };
    let reference = b.property(pair, "Ref", object.clone(), 1, 0, 0);
    let data = b.structure("Pair", 0, reference);
    let data = [vec![0], b.saved(data)].concat();
    b.set_data(pair, data);
    let item = b.property(thing, "Item", object, 1, 0, 0);
    let structure = PropertyKind::Struct {
        structure: ObjectRef::from_raw(pair),
    };
    let element = b.property(thing, "Element", structure.clone(), 1, 0, 0);
    let map = PropertyKind::Map {
        key: ObjectRef::Null,
        value: ObjectRef::Null,
    };
    let lookup = b.property(thing, "Lookup", map, 1, 0, 0);
    let array = |inner: i32| PropertyKind::Array {
        inner: ObjectRef::from_raw(inner),
    };
    let pairs = b.property(thing, "Pairs", array(element), 1, 0, lookup);
    let pair_property = b.property(thing, "Pair", structure, 1, 0, pairs);
    let items = b.property(thing, "Items", array(item), 1, 0, pair_property);
    b.set_class(thing, 0, items, Vec::new());
    b.write(dir, "Kinds.u");
}

fn packages(dir: &Path) -> Packages {
    Packages::new(vec![SearchPath::from_pattern(dir, "*.u")])
}

/// A sound's data, saved at `offset`: no tags, then the sound.
fn sound_data(b: &mut Builder, offset: usize) -> Vec<u8> {
    let wav = b.name("WAV");
    let mut saver = Saver::new(128, 29).at(offset + 1);
    Sound {
        file_type: NameRef(wav),
        likelihood: Some(0.5),
        data: LazyArray {
            seek_pos: None,
            items: b"RIFF".to_vec(),
        },
    }
    .serialize(&mut saver)
    .unwrap();
    [vec![0], saver.into_bytes()].concat()
}

/// `Things`: a sound `Snd.Klaxon` (the group after it in the table), a
/// `Thing` `Box` that refers to it and to `Other.Grp.Far`, and `Empty`,
/// with no data.
fn things() -> Arc<Package> {
    let mut b = Builder::new();
    let engine = b.package("Engine");
    let sound = b.import("Core", "Class", engine, "Sound");
    let group = b.core_class("Package");
    let kinds = b.package("Kinds");
    let thing = b.import("Core", "Class", kinds, "Thing");
    let other = b.package("Other");
    let grp = b.import("Core", "Package", other, "Grp");
    let far = b.import("Engine", "Texture", grp, "Far");
    let klaxon = b.export(sound, 0, "Klaxon");
    let snd = b.export(group, 0, "Snd");
    b.exports[klaxon as usize - 1].outer = snd;
    b.set_flags(klaxon, 0x000F_0004);
    b.set_data(snd, vec![0]);
    let boxed = b.export(thing, 0, "Box");
    b.export(thing, 0, "Empty");
    let nothing = b.import("Core", "Class", engine, "Nothing");
    let bag = b.export(nothing, 0, "Bag");
    let mut tags = Vec::new();
    // Items=(Klaxon, Far): a list, by its declaration.
    let mut items = index(2);
    items.extend(index(klaxon));
    items.extend(index(far));
    tags.extend(b.simple("Items", ARRAY, &items));
    // Pair=(Ref=Far): a struct of tags.
    let mut pair = b.simple("Ref", OBJECT, &index(far));
    pair.push(0);
    tags.extend(b.prop("Pair", STRUCT, Some("Pair"), None, &pair, pair.len()));
    // Pairs=((Ref=Klaxon)): a list of structs, by its declaration; Loose,
    // the same without one.
    let mut element = b.simple("Ref", OBJECT, &index(klaxon));
    element.push(0);
    let pairs = [index(1), element].concat();
    tags.extend(b.simple("Pairs", ARRAY, &pairs));
    let mut loose = b.simple("Loose", ARRAY, &pairs);
    loose.push(0);
    b.set_data(bag, loose);
    // OnHit=Box.Hit, and a name.
    let hit = b.name("Hit");
    let delegate = [index(boxed), index(hit)].concat();
    tags.extend(b.simple("OnHit", DELEGATE, &delegate));
    let hello = b.name("Hello");
    tags.extend(b.simple("Label", NAME, &index(hello)));
    tags.push(0);
    b.set_data(boxed, tags);
    // The sound's lazy array holds where it ends in the file.
    let data = sound_data(&mut b, 0);
    b.set_data(klaxon, data);
    let offset = Package::from_bytes(&b.bytes()).unwrap().exports()[0]
        .serial_offset
        .unwrap() as usize;
    let data = sound_data(&mut b, offset);
    b.set_data(klaxon, data);
    let mut package = Package::from_bytes(&b.bytes()).unwrap();
    package.name = "Things".into();
    Arc::new(package)
}

fn editor() -> PackageEditor {
    PackageEditor::create("Mod", 0x9E2A_83C1, 128, 29).unwrap()
}

/// The export at `path` (`Snd.Klaxon`).
fn find(package: &Package, path: &str) -> usize {
    (0..package.exports().len())
        .find(|&i| package.path(ObjectRef::Export(i)).as_deref() == Some(path))
        .unwrap_or_else(|| panic!("no {path}"))
}

/// The hooks a shared slot holds when the package is written.
struct Slot(Arc<Mutex<Option<Arc<dyn SaveHooks>>>>);

struct Remap(Reorder);

impl SaveHooks for Remap {
    fn object(&self, object: ObjectRef) -> ObjectRef {
        self.0.object(object)
    }

    fn name(&self, name: NameRef) -> NameRef {
        self.0.name(name)
    }
}

/// A merged package, written and read again, and the packages to read it
/// with.
fn merged(editor: &PackageEditor, dir: &Path) -> (Arc<Package>, Packages) {
    let packages = packages(dir);
    let bytes = editor.to_bytes(&packages).unwrap();
    let mut package = Package::from_bytes(&bytes).unwrap();
    package.name = "Mod".into();
    let package = packages.add(package);
    (package, packages)
}

fn check(package: &Arc<Package>, packages: &Packages) {
    let path = |object: ObjectRef| package.full_path(object).unwrap();
    // The group is the sound's outer, after it as in the source.
    let klaxon = find(package, "Snd.Klaxon");
    let snd = find(package, "Snd");
    assert_eq!(package.exports()[klaxon].outer, ObjectRef::Export(snd));
    assert_eq!(package.exports()[klaxon].flags, ObjectFlags(0x000F_0004));
    // Its data is only the `None` that ends its tags.
    let none = package.export_data(snd);
    assert_eq!(none.len(), 1);
    assert_eq!(&*package.names()[none[0] as usize].name, "None");
    let (sound, end) = package.read_native::<Sound>(klaxon, 1).unwrap();
    assert_eq!(end, package.export_data(klaxon).len());
    assert_eq!(&*package.names()[sound.file_type.0 as usize].name, "WAV");
    assert_eq!(sound.likelihood, Some(0.5));
    assert_eq!(sound.data.items, b"RIFF");
    // The object's tags refer to the same objects, by this package's
    // references and names.
    let boxed = find(package, "Box");
    assert_eq!(path(package.exports()[boxed].class), "Kinds.Thing");
    let tags: Vec<_> = packages
        .properties(package, boxed)
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let Value::List(items) = &tags[0].value else {
        panic!("{:?}", tags[0].value)
    };
    let items: Vec<_> = items
        .iter()
        .map(|item| match item {
            Value::Object(object) => path(*object),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(items, ["Mod.Snd.Klaxon", "Other.Grp.Far"]);
    let Value::Struct(pair) = &tags[1].value else {
        panic!("{:?}", tags[1].value)
    };
    let far = (0..package.imports().len())
        .find(|&i| path(ObjectRef::Import(i)) == "Other.Grp.Far")
        .unwrap();
    assert_eq!(pair[0].value, Value::Object(ObjectRef::Import(far)));
    let klaxon_ref = Value::Object(ObjectRef::Export(klaxon));
    let Value::List(pairs) = &tags[2].value else {
        panic!("{:?}", tags[2].value)
    };
    let Value::Struct(element) = &pairs[0] else {
        panic!("{:?}", pairs[0])
    };
    assert_eq!(element[0].value, klaxon_ref);
    assert_eq!(
        tags[3].value,
        Value::Delegate {
            object: ObjectRef::Export(boxed),
            function: "Hit".into()
        }
    );
    assert_eq!(tags[4].value, Value::Name("Hello".into()));
    // An array of structs whose class has no declarations.
    let bag = find(package, "Bag");
    let tags: Vec<_> = packages
        .properties(package, bag)
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let Value::StructArray(loose) = &tags[0].value else {
        panic!("{:?}", tags[0].value)
    };
    assert_eq!(loose[0][0].value, klaxon_ref);
    // No data stays no data.
    assert!(package.export_data(find(package, "Empty")).is_empty());
}

#[test]
fn a_package_s_objects_are_put_in_another() {
    let dir = TempDir::new().unwrap();
    kinds(dir.path());
    let packages = packages(dir.path());
    let mut editor = editor();
    // A group that's there already is used.
    let snd = editor.group("Snd").unwrap();
    let source = things();
    let made = editor
        .merge(Arc::clone(&source), &packages, || None)
        .unwrap();
    assert_eq!(made.len(), source.exports().len());
    assert_eq!(made[1], snd);
    assert_eq!(editor.exports().len(), 5);
    let (package, packages) = merged(&editor, dir.path());
    check(&package, &packages);
}

#[test]
fn merged_data_follows_the_hooks_after_it() {
    let dir = TempDir::new().unwrap();
    kinds(dir.path());
    let packages = packages(dir.path());
    let mut editor = editor();
    let slot = Slot(Arc::new(Mutex::new(None)));
    let hooks = Arc::clone(&slot.0);
    editor
        .merge(things(), &packages, move || hooks.lock().unwrap().clone())
        .unwrap();
    // The tables in another order, and the data told where things went.
    let reverse = |n: usize| (0..n).rev().collect::<Vec<_>>();
    let order = Reorder::new(
        reverse(editor.names().len()),
        reverse(editor.imports().len()),
        reverse(editor.exports().len()),
    );
    editor.reorder(&order).unwrap();
    *slot.0.lock().unwrap() = Some(Arc::new(Remap(order)));
    let (package, packages) = merged(&editor, dir.path());
    check(&package, &packages);
}

#[test]
fn an_actor_s_state_frame_is_merged() {
    let dir = TempDir::new().unwrap();
    kinds(dir.path());
    let packages = packages(dir.path());
    let mut b = Builder::new();
    let engine = b.package("Engine");
    let actor = b.import("Core", "Class", engine, "Actor");
    let tick = b.import("Core", "Function", actor, "Tick");
    let thing = b.export(actor, 0, "Thing");
    b.set_flags(thing, RF_HAS_STACK | 0x0007_0004);
    let frame = usagi_pkg::StateFrame {
        node: ObjectRef::from_raw(tick),
        state_node: ObjectRef::from_raw(tick),
        probe_mask: 3,
        latent_action: 0,
        offset: Some(-1),
    };
    let data = [b.saved(frame), vec![0]].concat();
    b.set_data(thing, data);
    let mut source = Package::from_bytes(&b.bytes()).unwrap();
    source.name = "Things".into();
    let mut editor = editor();
    // Imports here first, so that the frame's refer to others.
    editor
        .import("Core", "Package", ObjectRef::Null, "Other")
        .unwrap();
    editor.merge(Arc::new(source), &packages, || None).unwrap();
    let (package, _) = merged(&editor, dir.path());
    let (frame, _) = package.state_frame(find(&package, "Thing")).unwrap();
    let frame = frame.unwrap();
    assert_eq!(
        package.full_path(frame.node).as_deref(),
        Some("Engine.Actor.Tick")
    );
    assert_eq!(frame.state_node, frame.node);
    assert_eq!(frame.probe_mask, 3);
}

/// `Things` with `Bad`, an object whose data is `data`, of class
/// `class_package.class`, with `flags`.
fn with_bad(
    class_package: &str,
    class: &str,
    flags: u32,
    data: impl Fn(&mut Builder) -> Vec<u8>,
) -> Arc<Package> {
    let mut b = Builder::new();
    let package = b.package(class_package);
    let class = b.import("Core", "Class", package, class);
    let bad = b.export(class, 0, "Bad");
    b.set_flags(bad, flags);
    let bytes = data(&mut b);
    b.set_data(bad, bytes);
    let mut package = Package::from_bytes(&b.bytes()).unwrap();
    package.name = "Things".into();
    Arc::new(package)
}

#[test]
fn what_cant_be_merged_is_refused_and_nothing_changes() {
    let dir = TempDir::new().unwrap();
    kinds(dir.path());
    let packages = packages(dir.path());
    let refuse = |editor: &mut PackageEditor, source: Arc<Package>| {
        let (names, exports) = (editor.names().len(), editor.exports().len());
        let error = editor
            .merge(source, &packages, || None)
            .unwrap_err()
            .to_string();
        assert_eq!(
            (editor.names().len(), editor.exports().len()),
            (names, exports)
        );
        error
    };
    let tags = |_: &mut Builder, tags: Vec<Vec<u8>>| [tags.concat(), vec![0]].concat();
    let raw = |b: &mut Builder| b.simple("Odd", INT, &[1, 2, 3]);
    let cases: Vec<(Arc<Package>, &str)> = vec![
        // A class: its own package's object.
        (
            {
                let mut b = Builder::new();
                b.class("Klass", 0, 0, Vec::new());
                let mut package = Package::from_bytes(&b.bytes()).unwrap();
                package.name = "Things".into();
                Arc::new(package)
            },
            "is a class",
        ),
        // Data that doesn't read: a state frame, a tag, a sound.
        (
            with_bad("Engine", "Actor", RF_HAS_STACK | 0x0007_0004, |_| vec![1]),
            "the data ends in the state frame",
        ),
        (
            with_bad("Engine", "Nothing", 0x0007_0004, |_| vec![0x3F]),
            "name 63 is out of range",
        ),
        (
            with_bad("Engine", "Sound", 0x0007_0004, |_| vec![0]),
            "the data ends in the sound",
        ),
        (
            with_bad("Core", "IntProperty", 0x0007_0004, |b| {
                [vec![0], b.saved(usagi_pkg::PropertyDecl::default())].concat()
            }),
            "is a property declaration",
        ),
        (
            with_bad("Engine", "Nothing", 0x0007_0004, |_| vec![0, 1, 2]),
            "bytes after its tagged properties that no type reads",
        ),
        // Values whose bytes aren't known to hold no names or objects.
        (
            with_bad("Engine", "Nothing", 0x0007_0004, |b| {
                let value = raw(b);
                tags(b, vec![value])
            }),
            "has a Odd value",
        ),
        (
            with_bad("Engine", "Nothing", 0x0007_0004, |b| {
                let value = b.simple("Ints", ARRAY, &[index(1), ints(&[7])].concat());
                tags(b, vec![value])
            }),
            "has a Ints array",
        ),
        (
            with_bad("Engine", "Nothing", 0x0007_0004, |b| {
                let mut inner = raw(b);
                inner.push(0);
                let value = b.prop("Pair", STRUCT, Some("Pair"), None, &inner, inner.len());
                tags(b, vec![value])
            }),
            "has a Pair value",
        ),
        (
            with_bad("Engine", "Nothing", 0x0007_0004, |b| {
                let mut inner = raw(b);
                inner.push(0);
                let value = b.simple("Pairs", ARRAY, &[index(1), inner].concat());
                tags(b, vec![value])
            }),
            "has a Pairs value",
        ),
        (
            with_bad("Kinds", "Thing", 0x0007_0004, |b| {
                let value = b.simple("Lookup", MAP, &[]);
                tags(b, vec![value])
            }),
            "has a Lookup value",
        ),
        (
            with_bad("Kinds", "Thing", 0x0007_0004, |b| {
                let mut inner = raw(b);
                inner.push(0);
                let value = b.simple("Pairs", ARRAY, &[index(1), inner].concat());
                tags(b, vec![value])
            }),
            "has a Pairs value",
        ),
        // An import of the package it's merged into.
        (
            with_bad("Mod", "Thing", 0x0007_0004, |_| Vec::new()),
            "Things refers to Mod, the package it's merged into",
        ),
    ];
    for (source, error) in cases {
        let got = refuse(&mut editor(), source);
        assert!(got.contains(error), "{got} (wanted {error})");
    }
    // Another version.
    let mut old = PackageEditor::create("Mod", 0x9E2A_83C1, 128, 0).unwrap();
    assert!(
        refuse(&mut old, things()).contains("is version 128 (licensee 29), not 128 (licensee 0)")
    );
    // A path that's taken by what isn't a group, here or there.
    let mut taken = editor();
    taken.add_empty(ObjectRef::Null, ObjectRef::Null, "Box", ObjectFlags(0));
    assert!(refuse(&mut taken, things()).contains("Box is in Mod already"));
    let mut taken = editor();
    let engine = taken
        .import("Core", "Package", ObjectRef::Null, "Engine")
        .unwrap();
    let texture = taken.import("Core", "Class", engine, "Texture").unwrap();
    taken.add_empty(texture, ObjectRef::Null, "Snd", ObjectFlags(0));
    assert!(refuse(&mut taken, things()).contains("Snd is in Mod already"));
}
