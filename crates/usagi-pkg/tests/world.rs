//! Levels, terrains, fonts and procedural sounds: native data read and
//! written by one function.

mod common;

use common::{ExportBytes, PackageBytes, SummaryBytes, name};
use usagi_pkg::archive::{Archive, FString, Loader, Saver, Serialize};
use usagi_pkg::*;

fn package(version: u16, licensee: u16) -> Package {
    let bytes = PackageBytes {
        summary: SummaryBytes {
            file_version: u32::from(version) | u32::from(licensee) << 16,
            ..SummaryBytes::default()
        },
        names: vec![name("None")],
        imports: Vec::new(),
        exports: vec![ExportBytes::default(), ExportBytes::default()],
        data: vec![Vec::new(), Vec::new()],
    }
    .bytes();
    Package::from_bytes(&bytes).unwrap()
}

fn saved<T: Serialize>(version: u16, licensee: u16, mut value: T) -> Vec<u8> {
    let mut saver = Saver::new(version, licensee);
    value.serialize(&mut saver).unwrap();
    saver.into_bytes()
}

/// Reads from all of `bytes`, checking that fewer won't do.
fn loaded<T: Serialize + std::fmt::Debug>(version: u16, licensee: u16, bytes: &[u8]) -> T {
    let package = package(version, licensee);
    for len in 0..bytes.len() {
        let mut loader = Loader::new(&package, &bytes[..len]);
        assert!(
            T::default().serialize(&mut loader).is_err(),
            "{} bytes",
            len
        );
    }
    let mut loader = Loader::new(&package, bytes);
    let mut value = T::default();
    value.serialize(&mut loader).unwrap();
    assert_eq!(loader.pos(), bytes.len());
    value
}

/// Writes and reads back `value`, which must give it back.
fn round_trip<T: Serialize + Clone + PartialEq + std::fmt::Debug>(
    version: u16,
    licensee: u16,
    value: &T,
) {
    let bytes = saved(version, licensee, value.clone());
    assert_eq!(&loaded::<T>(version, licensee, &bytes), value);
}

/// What reading `bytes` as a `T` fails with.
fn invalid<T: Serialize + std::fmt::Debug>(version: u16, licensee: u16, bytes: &[u8]) -> String {
    let package = package(version, licensee);
    let mut loader = Loader::new(&package, bytes);
    match T::default().serialize(&mut loader) {
        Err(Error::InvalidData { reason, .. }) => reason,
        other => panic!("expected invalid data, got {:?}", other),
    }
}

fn v(x: f32, y: f32, z: f32) -> Vector {
    Vector { x, y, z }
}

fn text(text: &str) -> FString {
    let mut bytes: Vec<u8> = text.bytes().collect();
    bytes.push(0);
    FString::Latin1(bytes)
}

#[test]
fn procedural_sounds() {
    round_trip(
        128,
        29,
        &ProceduralSound {
            likelihood: 1.0,
            base_sound: ObjectRef::Export(1),
            pitch_modification: 5.0,
            volume_modification: -10.0,
            pitch_variance: 2.0,
            volume_variance: 3.0,
        },
    );
}

#[test]
fn fonts() {
    let font = Font {
        characters: vec![
            FontCharacter {
                start_u: 1,
                start_v: 2,
                u_size: 8,
                v_size: 12,
                texture_index: 0,
            },
            FontCharacter {
                start_u: 9,
                start_v: 2,
                u_size: 8,
                v_size: 12,
                texture_index: 1,
            },
        ],
        textures: vec![ObjectRef::Export(0), ObjectRef::Export(1)],
        kerning: -1,
        remap: vec![RemappedCharacter {
            character: 0x65E5,
            glyph: 3,
        }],
        is_remapped: 1,
    };
    round_trip(128, 29, &font);
    // Before version 69 there is no remap: it isn't written, or read.
    let plain = Font {
        remap: Vec::new(),
        is_remapped: 0,
        ..font.clone()
    };
    round_trip(68, 29, &plain);
    assert!(saved(68, 29, font.clone()).len() < saved(128, 29, font).len());
    // Fonts before licensee version 29 are converted when the engine reads
    // them, so they can't be written as they were.
    let reason = invalid::<Font>(128, 28, &[]);
    assert!(reason.contains("licensee version 29"), "{}", reason);
}

#[test]
fn terrains() {
    let terrain = TerrainInfo {
        sectors: vec![ObjectRef::Export(0), ObjectRef::Export(1)],
        vertices: vec![v(0.0, 0.0, 1.0), v(1.0, 0.0, 2.0), v(0.0, 1.0, 3.0)],
        sectors_x: 2,
        sectors_y: 1,
        face_normals: vec![TerrainNormals {
            normal1: v(0.0, 0.0, 1.0),
            normal2: v(0.0, 1.0, 0.0),
        }],
        to_world: Coords {
            origin: v(1.0, 2.0, 3.0),
            x_axis: v(1.0, 0.0, 0.0),
            y_axis: v(0.0, 1.0, 0.0),
            z_axis: v(0.0, 0.0, 1.0),
        },
        to_heightmap: Coords::default(),
        heightmap_x: 2,
        heightmap_y: 2,
        quad_visibility: None,
        vertex_colors: Some(vec![Color {
            r: 1,
            g: 2,
            b: 3,
            a: 4,
        }]),
    };
    round_trip(128, 29, &terrain);
    // Between 83 and 117 there are no vertex colours.
    let old = TerrainInfo {
        vertex_colors: None,
        ..terrain.clone()
    };
    round_trip(116, 29, &old);
    // In versions 86 and 87 there is a bitmap of the visible quads.
    let bitmap = TerrainInfo {
        quad_visibility: Some(vec![0xFFFF_FFFF, 1]),
        ..old
    };
    round_trip(86, 29, &bitmap);
    round_trip(87, 29, &bitmap);
    let reason = invalid::<TerrainInfo>(82, 29, &[]);
    assert!(reason.contains("before version 83"), "{}", reason);
}

#[test]
fn levels() {
    let level = Level {
        actors: vec![ObjectRef::Export(0), ObjectRef::Null, ObjectRef::Export(1)],
        actors_max: 4,
        url: Url {
            protocol: text("unreal"),
            host: text(""),
            map: text("Index"),
            portal: text(""),
            options: vec![text("Game=Foo"), text("Bar")],
            port: 7777,
            valid: 1,
        },
        model: ObjectRef::Export(1),
        time: 12.5,
        first_deleted: ObjectRef::Null,
        text_blocks: vec![ObjectRef::Null; LEVEL_TEXT_BLOCKS],
        travel_info: vec![TravelItem {
            key: text("Key"),
            value: text("Value"),
        }],
    };
    round_trip(128, 29, &level);
    let plain = Level {
        travel_info: Vec::new(),
        ..level
    };
    round_trip(98, 29, &plain);

    // Text blocks are always 16.
    let short = Level {
        text_blocks: vec![ObjectRef::Export(0)],
        ..plain
    };
    let bytes = saved(128, 29, short);
    let back: Level = loaded(128, 29, &bytes);
    assert_eq!(back.text_blocks.len(), LEVEL_TEXT_BLOCKS);
    assert_eq!(back.text_blocks[0], ObjectRef::Export(0));

    let reason = invalid::<Level>(97, 29, &[]);
    assert!(reason.contains("before version 98"), "{}", reason);
    // A negative number of actors.
    let reason = invalid::<Level>(128, 29, &[0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0]);
    assert!(reason.contains("has"), "{}", reason);
}
