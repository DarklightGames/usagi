//! Writing an export's data again through its type (`Package::resave`).

mod common;

use common::builder::Builder;
use usagi_pkg::archive::{Archive, LazyArray, Saver, Serialize};
use usagi_pkg::{
    Const, ConvexVolume, Enum, Error, Font, Function, KMeshProps, Level, LodMesh, MeshAnimation,
    Mipmap, Model, ObjectRef, Package, Packages, Palette, Polys, ProceduralSound, PropertyDecl,
    PropertyKind, Resaved, SearchPath, SkeletalMesh, Sound, SoundGroup, State, StateFrame,
    StaticMesh, StaticMeshInstance, Struct, TerrainInfo, TerrainSector, TextBuffer, Texture,
    VertMesh,
};

const HAS_STACK: u32 = 0x0200_0000;

/// The data of an export, at the offset it's saved for.
type Data<'a> = &'a dyn Fn(usize) -> Vec<u8>;

/// A package with one export, of class `class` (`Engine.Texture`), with
/// these flags, and the data that `data` makes for the offset it's at. The
/// data must be as long whatever the offset.
fn package(class: &str, flags: u32, data: Data) -> Package {
    let (package, class_name) = class.split_once('.').unwrap();
    let mut b = Builder::new();
    let package = b.package(package);
    let class = b.import("Core", "Class", package, class_name);
    let export = b.export(class, 0, "Thing");
    b.set_flags(export, flags | 0x0007_0004);
    finish(b, export, data)
}

fn finish(mut b: Builder, export: i32, data: Data) -> Package {
    b.set_data(export, data(0));
    let offset = Package::from_bytes(&b.bytes()).unwrap().exports()[export as usize - 1]
        .serial_offset
        .unwrap();
    b.set_data(export, data(offset as usize));
    let mut package = Package::from_bytes(&b.bytes()).unwrap();
    package.name = "MyPkg".to_string();
    package
}

/// Writes `parts` one after the other, as if at `offset` in a file.
fn saved(offset: usize, parts: &mut [&mut dyn Serialize2]) -> Vec<u8> {
    let mut saver = Saver::new(128, 29).at(offset);
    for part in parts {
        part.save(&mut saver);
    }
    saver.into_bytes()
}

/// What `saved` takes: values and raw bytes.
trait Serialize2 {
    fn save(&mut self, saver: &mut Saver);
}

impl<T: Serialize> Serialize2 for T {
    fn save(&mut self, saver: &mut Saver) {
        self.serialize(saver).unwrap();
    }
}

struct Raw(Vec<u8>);

impl Serialize2 for Raw {
    fn save(&mut self, saver: &mut Saver) {
        saver.bytes(&mut self.0, 0, "raw").unwrap();
    }
}

/// An export with no tagged properties, then `value`: resaved at its own
/// offset it's as it was, at another the same value saved there.
fn assert_native<T: Serialize + Default + Clone>(class: &str, name: &'static str, value: T) {
    let data = |offset: usize| saved(offset, &mut [&mut Raw(vec![0]), &mut value.clone()]);
    let package = package(class, 0, &data);
    let at = package.exports()[0].serial_offset.unwrap() as usize;
    let (kind, bytes) = package.resave(0, at).unwrap();
    assert_eq!(kind, Resaved::Native(name), "{}", class);
    assert_eq!(bytes, package.export_data(0), "{}", class);
    let (_, moved) = package.resave(0, at + 1000).unwrap();
    assert_eq!(moved, data(at + 1000), "{}", class);
}

#[test]
fn an_export_with_no_data_is_empty() {
    let mut b = Builder::new();
    let class = b.core_class("Package");
    b.export(class, 0, "Empty");
    let package = Package::from_bytes(&b.bytes()).unwrap();
    assert_eq!(package.resave(0, 0).unwrap(), (Resaved::Empty, Vec::new()));
}

#[test]
fn tagged_properties_are_copied() {
    let package = package("Engine.Actor", 0, &|_| vec![0]);
    let (kind, bytes) = package.resave(0, 4).unwrap();
    assert_eq!(kind, Resaved::Tagged);
    assert_eq!(bytes, [0]);
}

#[test]
fn native_data_is_written_by_its_type() {
    assert_native("Engine.Palette", "Engine.Palette", Palette::default());
    assert_native("Engine.Sound", "Engine.Sound", Sound::default());
    assert_native(
        "Engine.SoundGroup",
        "Engine.SoundGroup",
        SoundGroup::default(),
    );
    assert_native("Engine.Polys", "Engine.Polys", Polys::default());
    assert_native("Engine.Model", "Engine.Model", Model::default());
    assert_native(
        "Engine.StaticMesh",
        "Engine.StaticMesh",
        StaticMesh::default(),
    );
    assert_native(
        "Engine.StaticMeshInstance",
        "Engine.StaticMeshInstance",
        StaticMeshInstance::default(),
    );
    assert_native(
        "Engine.ConvexVolume",
        "Engine.ConvexVolume",
        ConvexVolume::default(),
    );
    let lod_mesh = LodMesh {
        internal_version: 2,
        ..LodMesh::default()
    };
    assert_native(
        "Engine.VertMesh",
        "Engine.VertMesh",
        VertMesh {
            lod_mesh: lod_mesh.clone(),
            ..VertMesh::default()
        },
    );
    assert_native(
        "Engine.SkeletalMesh",
        "Engine.SkeletalMesh",
        SkeletalMesh {
            lod_mesh,
            ..SkeletalMesh::default()
        },
    );
    assert_native(
        "Engine.MeshAnimation",
        "Engine.MeshAnimation",
        MeshAnimation::default(),
    );
    assert_native(
        "Engine.KMeshProps",
        "Engine.KMeshProps",
        KMeshProps::default(),
    );
    assert_native(
        "Engine.TerrainSector",
        "Engine.TerrainSector",
        TerrainSector::default(),
    );
    assert_native(
        "Engine.ProceduralSound",
        "Engine.ProceduralSound",
        ProceduralSound::default(),
    );
    assert_native("Engine.Font", "Engine.Font", Font::default());
    assert_native("Engine.Level", "Engine.Level", Level::default());
    assert_native(
        "Engine.TerrainInfo",
        "Engine.TerrainInfo",
        TerrainInfo::default(),
    );
    assert_native("Core.TextBuffer", "Core.TextBuffer", TextBuffer::default());
    assert_native("Core.Enum", "Core.Enum", Enum::default());
    assert_native("Core.Const", "Core.Const", Const::default());
    assert_native("Core.Struct", "Core.Struct", Struct::default());
    assert_native("Core.State", "Core.State", State::default());
    assert_native("Core.Function", "Core.Function", Function::default());
}

#[test]
fn a_textures_mipmaps_move_with_it() {
    let texture = Texture {
        mips: vec![Mipmap {
            data: LazyArray {
                seek_pos: None,
                items: vec![1, 2, 3, 4],
            },
            u_size: 2,
            v_size: 2,
            u_bits: 1,
            v_bits: 1,
        }],
    };
    assert_native("Engine.Texture", "Engine.Texture", texture);
}

#[test]
fn property_declarations_are_written_by_their_kind() {
    for class in [
        "IntProperty",
        "FloatProperty",
        "BoolProperty",
        "ByteProperty",
        "ObjectProperty",
        "StructProperty",
    ] {
        let kind = PropertyKind::of_class(class).unwrap();
        let declaration = PropertyDecl {
            kind,
            array_dim: 1,
            ..PropertyDecl::default()
        };
        let data =
            |offset: usize| saved(offset, &mut [&mut Raw(vec![0]), &mut declaration.clone()]);
        let package = package(&format!("Core.{}", class), 0, &data);
        let (kind, bytes) = package.resave(0, 0).unwrap();
        assert_eq!(kind, Resaved::Native("Core.Property"), "{}", class);
        assert_eq!(bytes, package.export_data(0), "{}", class);
    }
}

#[test]
fn a_state_frame_comes_first() {
    let frame = StateFrame {
        node: ObjectRef::Export(0),
        offset: Some(7),
        probe_mask: 5,
        ..StateFrame::default()
    };
    let data = |_| saved(0, &mut [&mut frame.clone(), &mut Raw(vec![0])]);
    let package = package("Engine.Actor", HAS_STACK, &data);
    let (kind, bytes) = package.resave(0, 0).unwrap();
    assert_eq!(kind, Resaved::Tagged);
    assert_eq!(bytes, package.export_data(0));
}

#[test]
fn a_class_is_its_data_then_its_defaults() {
    let mut b = Builder::new();
    let class = b.class("Thing", 0, 0, Vec::new());
    // Defaults with a property.
    let defaults = b.simple("Value", 2, &7i32.to_le_bytes());
    b.set_class(class, 0, 0, defaults);
    let package = Package::from_bytes(&b.bytes()).unwrap();
    let (kind, bytes) = package.resave(0, 0).unwrap();
    assert_eq!(kind, Resaved::Class);
    assert_eq!(bytes, package.export_data(0));
}

fn assert_unwritable(package: &Package, what: &str) {
    match package.resave(0, 0) {
        Err(Error::Unwritable(message)) => assert!(message.contains(what), "{}", message),
        other => panic!("expected an error with {:?}, got {:?}", what, other),
    }
}

#[test]
fn data_that_no_type_reads_is_an_error() {
    // After the tagged properties of a class we have no type for.
    assert_unwritable(
        &package("Engine.Actor", 0, &|_| vec![0, 1, 2, 3]),
        "has 3 bytes after its tagged properties that no type reads",
    );
    // After what a type read: a subclass with more.
    let texture = Texture::default();
    let data = |offset: usize| {
        saved(
            offset,
            &mut [&mut Raw(vec![0]), &mut texture.clone(), &mut Raw(vec![9])],
        )
    };
    assert_unwritable(
        &package("Engine.Texture", 0, &data),
        "has 1 bytes after Engine.Texture that no type reads",
    );
}

#[test]
fn a_class_whose_defaults_end_early_is_an_error() {
    let mut b = Builder::new();
    let class = b.class("Thing", 0, 0, Vec::new());
    let mut bytes = b.data[class as usize - 1].clone();
    bytes.extend([1, 2, 3]);
    b.set_data(class, bytes);
    let package = Package::from_bytes(&b.bytes()).unwrap();
    assert_unwritable(&package, "after its default properties that no type reads");
}

#[test]
fn malformed_data_is_an_error() {
    // A property tag that runs off the end.
    let package = package("Engine.Actor", 0, &|_| vec![1]);
    assert!(matches!(
        package.resave(0, 0),
        Err(Error::InvalidData { .. })
    ));
}

#[test]
fn malformed_state_frames_classes_and_properties_are_errors() {
    let invalid = |package: &Package| {
        assert!(
            matches!(package.resave(0, 0), Err(Error::InvalidData { .. })),
            "{:?}",
            package.resave(0, 0)
        )
    };
    // A state frame that ends too soon.
    invalid(&package("Engine.Actor", HAS_STACK, &|_| vec![1, 2, 3]));
    // A class that ends in the middle of its native data.
    let mut b = Builder::new();
    let class = b.class("Thing", 0, 0, Vec::new());
    let data = b.data[class as usize - 1][..5].to_vec();
    b.set_data(class, data);
    invalid(&Package::from_bytes(&b.bytes()).unwrap());
    // A class with a property tag that runs off the end of its defaults.
    let mut b = Builder::new();
    let class = b.class("Thing", 0, 0, vec![1]);
    let mut data = b.data[class as usize - 1].clone();
    data.pop();
    b.set_data(class, data);
    invalid(&Package::from_bytes(&b.bytes()).unwrap());
}

#[test]
fn textures_before_their_mipmaps_are_read_are_errors() {
    let mut b = Builder::new();
    b.version = 100;
    let package = b.package("Engine");
    let class = b.import("Core", "Class", package, "Texture");
    let export = b.export(class, 0, "Thing");
    b.set_data(export, vec![0]);
    let package = Package::from_bytes(&b.bytes()).unwrap();
    assert!(matches!(
        package.resave(0, 0),
        Err(Error::InvalidData { .. })
    ));
}

#[test]
fn a_property_declaration_with_more_after_it_is_an_error() {
    let declaration = PropertyDecl {
        kind: PropertyKind::Int,
        array_dim: 1,
        ..PropertyDecl::default()
    };
    let data = |_| {
        saved(
            0,
            &mut [
                &mut Raw(vec![0]),
                &mut declaration.clone(),
                &mut Raw(vec![9]),
            ],
        )
    };
    assert_unwritable(
        &package("Core.IntProperty", 0, &data),
        "after Core.Property",
    );
    // And one that ends too soon.
    let package = package("Core.IntProperty", 0, &|_| vec![0, 1]);
    assert!(matches!(
        package.resave(0, 0),
        Err(Error::InvalidData { .. })
    ));
}

#[test]
fn native_data_that_is_malformed_or_followed_by_more_is_an_error() {
    // A text buffer that ends too soon.
    let short = package("Core.TextBuffer", 0, &|_| vec![0, 1, 2]);
    assert!(matches!(short.resave(0, 0), Err(Error::InvalidData { .. })));
    // One with a byte after it.
    let data = |_| {
        saved(
            0,
            &mut [
                &mut Raw(vec![0]),
                &mut TextBuffer::default(),
                &mut Raw(vec![9]),
            ],
        )
    };
    assert_unwritable(
        &package("Core.TextBuffer", 0, &data),
        "after Core.TextBuffer that no type reads",
    );
}

/// `Engine.u` with classes `Texture` and `Cubemap`, which extends it; and a
/// package `Map` with a `Cubemap` in it, with `data`.
fn cubemap_packages(dir: &std::path::Path, data: &[u8]) -> Packages {
    let mut engine = Builder::new();
    let texture = engine.class("Texture", 0, 0, Vec::new());
    engine.class("Cubemap", texture, 0, Vec::new());
    engine.write(dir, "Engine.u");

    let mut map = Builder::new();
    let package = map.package("Engine");
    let class = map.import("Core", "Class", package, "Cubemap");
    let export = map.export(class, 0, "Sky");
    map.set_data(export, data.to_vec());
    map.write(dir, "Map.u");
    Packages::new(vec![SearchPath::from_pattern(dir, "*.u")])
}

#[test]
fn a_subclass_is_written_as_its_superclass_when_the_declarations_are_found() {
    let dir = tempfile::tempdir().unwrap();
    let data = saved(0, &mut [&mut Raw(vec![0]), &mut Texture::default()]);
    let packages = cubemap_packages(dir.path(), &data);
    let map = packages.get("Map").unwrap();
    let (kind, bytes) = packages.resave(&map, 0, 0).unwrap();
    assert_eq!(kind, Resaved::Native("Engine.Texture"));
    assert_eq!(bytes, data);
    // Without them, it isn't known to be a texture.
    assert!(matches!(map.resave(0, 0), Err(Error::Unwritable(_))));
}

#[test]
fn a_class_the_engine_declares_in_cpp_has_no_chain_to_follow() {
    let dir = tempfile::tempdir().unwrap();
    let packages = Packages::new(vec![SearchPath::from_pattern(dir.path(), "*.u")]);
    // `StaticMesh` is declared in C++ alone, and there's no `Engine.u`.
    let mut b = Builder::new();
    let package = b.package("Engine");
    let class = b.import("Core", "Class", package, "StaticMesh");
    let export = b.export(class, 0, "Thing");
    let data = |offset| saved(offset, &mut [&mut Raw(vec![0]), &mut StaticMesh::default()]);
    b.set_data(export, data(0));
    let offset = Package::from_bytes(&b.bytes()).unwrap().exports()[0]
        .serial_offset
        .unwrap();
    b.set_data(export, data(offset as usize));
    b.write(dir.path(), "Thing.u");
    let thing = packages.get("Thing").unwrap();
    let (kind, bytes) = packages
        .resave(
            &thing,
            0,
            thing.exports()[0].serial_offset.unwrap() as usize,
        )
        .unwrap();
    assert_eq!(kind, Resaved::Native("Engine.StaticMesh"));
    assert_eq!(bytes, thing.export_data(0));
}
