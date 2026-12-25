//! Making a package from objects of other packages
//! (`PackageEditor::compose`), as a merge of two versions writes it, and
//! what an object refers to (`Packages::references`).

mod common;

use std::sync::Arc;

use common::builder::*;
use common::index;
use usagi_pkg::archive::NameRef;
use usagi_pkg::diff::{Side, diff};
use usagi_pkg::{
    LEVEL_TEXT_BLOCKS, Level, ObjectRef, Package, PackageEditor, Packages, Pick, Poly, Polys,
};

/// `RF_HasStack` (`Core/Inc/UnObjBas.h`).
const RF_HAS_STACK: u32 = 0x0200_0000;

/// The imports every version has: `Engine`, its classes `Level`, `Actor`,
/// `Polys` and `Texture`, and `Engine.Actor.Tick`, a function.
struct Imports {
    level: i32,
    actor: i32,
    polys: i32,
    texture: i32,
    tick: i32,
}

fn imports(b: &mut Builder) -> Imports {
    let engine = b.package("Engine");
    let level = b.import("Core", "Class", engine, "Level");
    let actor = b.import("Core", "Class", engine, "Actor");
    let polys = b.import("Core", "Class", engine, "Polys");
    let texture = b.import("Core", "Class", engine, "Texture");
    let tick = b.import("Core", "Function", actor, "Tick");
    Imports {
        level,
        actor,
        polys,
        texture,
        tick,
    }
}

/// An actor's data: its state frame, then `tags` and the `None` after them.
fn actor_data(b: &mut Builder, tick: i32, tags: Vec<Vec<u8>>) -> Vec<u8> {
    let frame = usagi_pkg::StateFrame {
        node: ObjectRef::from_raw(tick),
        state_node: ObjectRef::from_raw(tick),
        probe_mask: 7,
        latent_action: 0,
        offset: Some(-1),
    };
    [b.saved(frame), tags.concat(), vec![0]].concat()
}

/// A level whose actors are `actors`.
fn level_data(b: &Builder, actors: Vec<ObjectRef>) -> Vec<u8> {
    let level = Level {
        actors_max: actors.len() as i32,
        actors,
        text_blocks: vec![ObjectRef::Null; LEVEL_TEXT_BLOCKS],
        ..Level::default()
    };
    [vec![0], b.saved(level)].concat()
}

/// A version of `Map`. Its level's actors are `LevelInfo0` (whose data
/// refers to `Box`, if it's there), then `names` (each an actor whose data
/// refers to the next, the last to `LevelInfo0`), then a `None`. `Brush`
/// is `Polys`, its polygon's texture `Walls.Brick` (an import) and its
/// actor `LevelInfo0`.
fn map(names: &[&str], extra_name: Option<&str>) -> Arc<Package> {
    let mut b = Builder::new();
    if let Some(extra) = extra_name {
        // Moves the names and imports after it.
        b.name(extra);
        b.package(extra);
    }
    let i = imports(&mut b);
    let walls = b.package("Walls");
    let brick = b.import("Engine", "Texture", walls, "Brick");
    let _ = i.texture;
    let level = b.export(i.level, 0, "myLevel");
    let info = b.export(i.actor, 0, "LevelInfo0");
    b.set_flags(info, PUBLIC | RF_HAS_STACK);
    let actors: Vec<i32> = names
        .iter()
        .map(|name| {
            let actor = b.export(i.actor, 0, name);
            b.set_flags(actor, PUBLIC | RF_HAS_STACK);
            actor
        })
        .collect();
    for (n, &actor) in actors.iter().enumerate() {
        let next = actors.get(n + 1).copied().unwrap_or(info);
        let tag = b.simple("Next", OBJECT, &index(next));
        let data = actor_data(&mut b, i.tick, vec![tag]);
        b.set_data(actor, data);
    }
    let boxed = names.iter().position(|n| *n == "Box").map(|n| actors[n]);
    let tags = boxed
        .map(|boxed| vec![b.simple("Touching", OBJECT, &index(boxed))])
        .unwrap_or_default();
    let data = actor_data(&mut b, i.tick, tags);
    b.set_data(info, data);
    let mut list = vec![ObjectRef::from_raw(info)];
    list.extend(actors.iter().map(|a| ObjectRef::from_raw(*a)));
    list.push(ObjectRef::Null);
    let data = level_data(&b, list);
    b.set_data(level, data);
    let brush = b.export(i.polys, 0, "Brush");
    let polys = Polys {
        max: 1,
        polys: vec![Poly {
            actor: ObjectRef::from_raw(info),
            material: ObjectRef::from_raw(brick),
            item_name: NameRef(b.name("Wall")),
            light_map_scale: Some(32.0),
            ..Poly::default()
        }],
    };
    let data = [vec![0], b.saved(polys)].concat();
    b.set_data(brush, data);
    let mut package = Package::from_bytes(&b.bytes()).unwrap();
    package.name = "Map".into();
    Arc::new(package)
}

fn find(package: &Package, path: &str) -> usize {
    (0..package.exports().len())
        .find(|&i| package.path(ObjectRef::Export(i)).as_deref() == Some(path))
        .unwrap_or_else(|| panic!("no {path}"))
}

fn pick<'a>(packages: &'a Packages, package: &'a Arc<Package>, path: &str) -> Pick<'a> {
    Pick::new(packages, package, find(package, path))
}

fn written(editor: &PackageEditor, packages: &Packages) -> Arc<Package> {
    let mut package = Package::from_bytes(&editor.to_bytes(packages).unwrap()).unwrap();
    package.name = "Map".into();
    Arc::new(package)
}

/// The level's actors, by path (`-` for none).
fn level_actors(package: &Package) -> Vec<String> {
    let level = find(package, "myLevel");
    let (level, _) = package.read_native::<Level>(level, 1).unwrap();
    level
        .actors
        .iter()
        .map(|a| package.path(*a).unwrap_or_else(|| "-".into()))
        .collect()
}

#[test]
fn two_versions_are_put_together() {
    let packages = Packages::new(Vec::new());
    // Ours has Box and Crate; theirs has Box, Crate and Shelf, with its
    // names and imports in another order.
    let ours = map(&["Box", "Crate"], None);
    let theirs = map(&["Box", "Crate", "Shelf"], Some("Moved"));
    // Ours' level, LevelInfo0 and Box; theirs' Crate (which refers to
    // theirs' Shelf) and Shelf, and the brush.
    let picks = [
        pick(&packages, &ours, "myLevel"),
        pick(&packages, &ours, "LevelInfo0"),
        pick(&packages, &ours, "Box"),
        pick(&packages, &theirs, "Crate"),
        pick(&packages, &theirs, "Shelf"),
        pick(&packages, &theirs, "Brush"),
    ];
    let editor = PackageEditor::compose(&ours, &picks).unwrap();
    let package = written(&editor, &packages);
    let paths: Vec<String> = (0..package.exports().len())
        .map(|i| package.path(ObjectRef::Export(i)).unwrap())
        .collect();
    assert_eq!(
        paths,
        ["myLevel", "LevelInfo0", "Box", "Crate", "Shelf", "Brush"]
    );
    // Ours' actors in its order (its none kept), then theirs' Shelf.
    assert_eq!(
        level_actors(&package),
        ["LevelInfo0", "Box", "Crate", "-", "Shelf"]
    );
    // Each object refers to the same objects by path, and the state frames
    // to the function.
    let reference = |export: usize| {
        let tags: Vec<_> = package
            .properties(export)
            .unwrap()
            .map(Result::unwrap)
            .collect();
        match &tags[0].value {
            usagi_pkg::Value::Object(o) => package.path(*o).unwrap(),
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(reference(find(&package, "Box")), "Crate");
    assert_eq!(reference(find(&package, "Crate")), "Shelf");
    assert_eq!(reference(find(&package, "Shelf")), "LevelInfo0");
    let (frame, _) = package.state_frame(find(&package, "Crate")).unwrap();
    let frame = frame.unwrap();
    assert_eq!(
        package.full_path(frame.node).as_deref(),
        Some("Engine.Actor.Tick")
    );
    assert_eq!(frame.probe_mask, 7);
    // Only the imports used, in the source's order (`Moved` isn't).
    let imports: Vec<String> = (0..package.imports().len())
        .map(|i| package.full_path(ObjectRef::Import(i)).unwrap())
        .collect();
    assert!(!imports.contains(&"Moved".to_string()), "{imports:?}");
    assert!(imports.contains(&"Walls.Brick".to_string()), "{imports:?}");
    // The brush's polygon, from theirs: its names and objects are this
    // package's.
    let brush = find(&package, "Brush");
    let (polys, _) = package.read_native::<Polys>(brush, 1).unwrap();
    let poly = &polys.polys[0];
    assert_eq!(package.path(poly.actor).as_deref(), Some("LevelInfo0"));
    assert_eq!(
        package.full_path(poly.material).as_deref(),
        Some("Walls.Brick")
    );
    assert_eq!(package.name(poly.item_name.0 as usize), "Wall");
}

#[test]
fn a_package_composed_of_itself_is_the_same() {
    let packages = Packages::new(Vec::new());
    let theirs = map(&["Box", "Crate"], Some("Moved"));
    let picks: Vec<Pick> = (0..theirs.exports().len())
        .map(|export| Pick::new(&packages, &theirs, export))
        .collect();
    let editor = PackageEditor::compose(&theirs, &picks).unwrap();
    let package = written(&editor, &packages);
    // Its imports are in another order (`Moved`, which nothing uses, is
    // gone): the native data is compared by what it holds, not by its
    // bytes.
    assert_ne!(package.imports().len(), theirs.imports().len());
    let side = |package| Side {
        packages: &packages,
        package,
        exports: None,
    };
    let d = diff(&side(&theirs), &side(&package));
    let changed: Vec<_> = d
        .exports
        .iter()
        .filter(|e| e.has_changes(false))
        .map(|e| &e.reference)
        .collect();
    assert!(changed.is_empty(), "{changed:?}");
    // But a polygon whose texture differs, differs.
    let other = {
        let mut b = Builder::new();
        let i = imports(&mut b);
        let walls = b.package("Walls");
        let stone = b.import("Engine", "Texture", walls, "Stone");
        let brush = b.export(i.polys, 0, "Brush");
        let polys = Polys {
            max: 1,
            polys: vec![Poly {
                material: ObjectRef::from_raw(stone),
                item_name: NameRef(b.name("Wall")),
                light_map_scale: Some(32.0),
                ..Poly::default()
            }],
        };
        let data = [vec![0], b.saved(polys)].concat();
        b.set_data(brush, data);
        let mut package = Package::from_bytes(&b.bytes()).unwrap();
        package.name = "Map".into();
        Arc::new(package)
    };
    let d = diff(&side(&theirs), &side(&other));
    let brush = d
        .exports
        .iter()
        .find(|e| e.reference.contains("Brush"))
        .unwrap();
    assert!(brush.native.is_some());
}

#[test]
fn what_s_missing_is_refused() {
    let packages = Packages::new(Vec::new());
    let ours = map(&["Box", "Crate"], None);
    let refuse = |picks: &[Pick]| match PackageEditor::compose(&ours, picks) {
        Ok(_) => panic!("composed"),
        Err(e) => e.to_string(),
    };
    // Box refers to Crate, which isn't there; the level's actors needn't
    // be, nor what LevelInfo0's Touching (volatile) refers to.
    let error = refuse(&[
        pick(&packages, &ours, "myLevel"),
        pick(&packages, &ours, "LevelInfo0"),
        pick(&packages, &ours, "Box"),
    ]);
    assert!(
        error.contains("Actor'Map.Box' refers to Actor'Map.Crate', which isn't in the package"),
        "{error}"
    );
    assert!(!error.contains("LevelInfo0' refers"), "{error}");
    // Picked twice.
    let twice = refuse(&[
        pick(&packages, &ours, "Brush"),
        pick(&packages, &ours, "Brush"),
    ]);
    assert!(
        twice.contains("Polys'Map.Brush' is picked twice"),
        "{twice}"
    );
    // Another version.
    let mut b = Builder::new();
    b.licensee = 0;
    let i = imports(&mut b);
    b.export(i.actor, 0, "Old");
    let mut old = Package::from_bytes(&b.bytes()).unwrap();
    old.name = "Map".into();
    let old = Arc::new(old);
    let version = refuse(&[Pick::new(&packages, &old, 0)]);
    assert!(
        version.contains("is version 128 (licensee 0), not 128 (licensee 29)"),
        "{version}"
    );
    // What can't be written: a class.
    let mut b = Builder::new();
    b.class("Klass", 0, 0, Vec::new());
    let mut class = Package::from_bytes(&b.bytes()).unwrap();
    class.name = "Map".into();
    let class = Arc::new(class);
    let unwritable = refuse(&[Pick::new(&packages, &class, 0)]);
    assert!(unwritable.contains("is a class"), "{unwritable}");
    // A level that doesn't read, even if it isn't picked: its actors
    // can't be known.
    let mut b = Builder::new();
    let i = imports(&mut b);
    let level = b.export(i.level, 0, "myLevel");
    b.set_data(level, vec![0, 1]);
    let thing = b.export(i.polys, 0, "Thing");
    let data = [vec![0], b.saved(Polys::default())].concat();
    b.set_data(thing, data);
    let mut broken = Package::from_bytes(&b.bytes()).unwrap();
    broken.name = "Map".into();
    let broken = Arc::new(broken);
    let unread = refuse(&[pick(&packages, &broken, "Thing")]);
    assert!(unread.contains("level"), "{unread}");
    // Many broken references: the first ten, and how many more.
    let names: Vec<String> = (0..25).map(|n| format!("Actor{n}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let many = map(&names, None);
    let picks: Vec<Pick> = names
        .iter()
        .step_by(2)
        .map(|name| pick(&packages, &many, name))
        .collect();
    let error = match PackageEditor::compose(&many, &picks) {
        Ok(_) => panic!("composed"),
        Err(e) => e.to_string(),
    };
    assert!(error.ends_with("; and 3 more"), "{error}");
}

#[test]
fn references_are_what_an_object_needs() {
    let packages = Packages::new(Vec::new());
    let ours = map(&["Box", "Crate"], None);
    let paths = |export: &str| -> Vec<String> {
        packages
            .references(&ours, find(&ours, export))
            .unwrap()
            .into_iter()
            .map(|o| ours.full_path(o).unwrap())
            .collect()
    };
    // The state frame's function (once), then the tag's object.
    assert_eq!(paths("Box"), ["Engine.Actor.Tick", "Map.Crate"]);
    // LevelInfo0's Touching is volatile: not needed.
    assert_eq!(paths("LevelInfo0"), ["Engine.Actor.Tick"]);
    assert_eq!(paths("Brush"), ["Map.LevelInfo0", "Walls.Brick"]);
    // What can't be read that way is an error.
    let mut b = Builder::new();
    b.class("Klass", 0, 0, Vec::new());
    let mut class = Package::from_bytes(&b.bytes()).unwrap();
    class.name = "Map".into();
    assert!(packages.references(&Arc::new(class), 0).is_err());
}

/// A version of `Anims`, an animation set `Set` of one bone (`bone`) and
/// `sequences`: each a name, a rate, and whether it has a notify whose
/// object is `Set.<name>Notify`. `extra` moves the names and imports.
fn anims(sequences: &[(&str, f32, bool)], bone: &str, extra: bool) -> Arc<Package> {
    use usagi_pkg::{AnimNotify, AnimSeq, MeshAnimation, MotionChunk, NamedBone};
    let mut b = Builder::new();
    if extra {
        b.name("Moved");
        b.package("Moved");
    }
    let engine = b.package("Engine");
    let class = b.import("Core", "Class", engine, "MeshAnimation");
    let notify_class = b.import("Core", "Class", engine, "AnimNotify");
    let set = b.export(class, 0, "Set");
    let notifies: Vec<Option<i32>> = sequences
        .iter()
        .map(|(name, _, notify)| {
            notify.then(|| {
                let notify = b.export(notify_class, set, &format!("{name}Notify"));
                b.set_data(notify, vec![0]);
                notify
            })
        })
        .collect();
    let bone = NameRef(b.name(bone));
    let group = NameRef(b.name("Group"));
    let function = NameRef(b.name("None"));
    let animation = MeshAnimation {
        internal_version: 1,
        ref_bones: vec![NamedBone {
            name: bone,
            flags: 0,
            parent: 0,
        }],
        moves: sequences
            .iter()
            .map(|(_, rate, _)| MotionChunk {
                track_time: *rate,
                ..MotionChunk::default()
            })
            .collect(),
        sequences: sequences
            .iter()
            .zip(&notifies)
            .map(|((name, rate, _), notify)| AnimSeq {
                bookmark: Some(0.0),
                name: NameRef(b.name(name)),
                groups: vec![group],
                num_frames: 1,
                notifies: notify
                    .iter()
                    .map(|&n| AnimNotify {
                        time: 0.5,
                        function,
                        object: Some(ObjectRef::from_raw(n)),
                    })
                    .collect(),
                rate: *rate,
                ..AnimSeq::default()
            })
            .collect(),
    };
    let data = [vec![0], b.saved(animation)].concat();
    b.set_data(set, data);
    let mut package = Package::from_bytes(&b.bytes()).unwrap();
    package.name = "Anims".into();
    Arc::new(package)
}

/// Sequence `name` of `package`'s `Set`.
fn sequence<'a>(
    packages: &'a Packages,
    package: &'a Arc<Package>,
    name: &str,
) -> usagi_pkg::Sequence<'a> {
    let export = find(package, "Set");
    let (set, _) = package
        .read_native::<usagi_pkg::MeshAnimation>(export, 1)
        .unwrap();
    let index = set
        .sequences
        .iter()
        .position(|s| package.name(s.name.0 as usize) == name)
        .unwrap();
    usagi_pkg::Sequence {
        packages,
        package,
        export,
        index,
    }
}

#[test]
fn an_animation_set_is_made_of_sequences_from_both() {
    let packages = Packages::new(Vec::new());
    // Ours added B; theirs added C, with a notify, its tables in another
    // order.
    let ours = anims(&[("A", 1.0, false), ("B", 2.0, false)], "Root", false);
    let theirs = anims(&[("A", 1.0, false), ("C", 3.0, true)], "root", true);
    let set = |sequences| Pick {
        sequences: Some(sequences),
        ..pick(&packages, &ours, "Set")
    };
    let picks = [
        set(vec![
            sequence(&packages, &ours, "A"),
            sequence(&packages, &ours, "B"),
            sequence(&packages, &theirs, "C"),
        ]),
        pick(&packages, &theirs, "Set.CNotify"),
    ];
    let editor = PackageEditor::compose(&ours, &picks).unwrap();
    let mut package = Package::from_bytes(&editor.to_bytes(&packages).unwrap()).unwrap();
    package.name = "Anims".into();
    let (made, _) = package
        .read_native::<usagi_pkg::MeshAnimation>(find(&package, "Set"), 1)
        .unwrap();
    let name = |n: NameRef| package.name(n.0 as usize).to_string();
    let names: Vec<String> = made.sequences.iter().map(|s| name(s.name)).collect();
    assert_eq!(names, ["A", "B", "C"]);
    // Each sequence's keys with it.
    let rates: Vec<f32> = made.moves.iter().map(|m| m.track_time).collect();
    assert_eq!(rates, [1.0, 2.0, 3.0]);
    assert_eq!(name(made.ref_bones[0].name), "Root");
    let c = &made.sequences[2];
    assert_eq!(name(c.groups[0]), "Group");
    assert_eq!(name(c.notifies[0].function), "None");
    assert_eq!(
        package.path(c.notifies[0].object.unwrap()).as_deref(),
        Some("Set.CNotify")
    );

    let refuse = |picks: &[Pick]| match PackageEditor::compose(&ours, picks) {
        Ok(_) => panic!("composed"),
        Err(e) => e.to_string(),
    };
    // C's notify left out.
    let error = refuse(&[set(vec![sequence(&packages, &theirs, "C")])]);
    assert!(
        error.contains("MeshAnimation'Anims.Set' refers to AnimNotify'Anims.Set.CNotify', which isn't in the package"),
        "{error}"
    );
    // A sequence that isn't there.
    let error = refuse(&[set(vec![usagi_pkg::Sequence {
        index: 5,
        ..sequence(&packages, &theirs, "A")
    }])]);
    assert!(
        error.contains("MeshAnimation'Anims.Set' has no sequence 5"),
        "{error}"
    );
    // Another skeleton.
    let other = anims(&[("D", 1.0, false)], "Pelvis", false);
    let error = refuse(&[set(vec![sequence(&packages, &other, "D")])]);
    assert!(
        error.contains("MeshAnimation'Anims.Set''s skeleton isn't MeshAnimation'Anims.Set''s"),
        "{error}"
    );
    // A set that doesn't read.
    let mut b = Builder::new();
    let engine = b.package("Engine");
    let class = b.import("Core", "Class", engine, "MeshAnimation");
    let unread = b.export(class, 0, "Set");
    b.set_data(unread, vec![0, 1]);
    let mut unread = Package::from_bytes(&b.bytes()).unwrap();
    unread.name = "Anims".into();
    let unread = Arc::new(unread);
    let error = refuse(&[set(vec![usagi_pkg::Sequence {
        packages: &packages,
        package: &unread,
        export: 0,
        index: 0,
    }])]);
    assert!(!error.is_empty());
    // Sequences for what isn't an animation set.
    let error = refuse(&[Pick {
        sequences: Some(Vec::new()),
        ..pick(&packages, &theirs, "Set.CNotify")
    }]);
    assert!(
        error.contains("AnimNotify'Anims.Set.CNotify' isn't an animation set"),
        "{error}"
    );
}
