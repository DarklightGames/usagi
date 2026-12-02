//! Terrain sectors.

mod common;

use common::{ExportBytes, PackageBytes, SummaryBytes, name};
use usagi_pkg::archive::{Archive, Loader, Saver, Serialize};
use usagi_pkg::*;

fn package(version: u16) -> Package {
    let bytes = PackageBytes {
        summary: SummaryBytes {
            file_version: u32::from(version) | 29 << 16,
            ..SummaryBytes::default()
        },
        names: vec![name("None")],
        imports: Vec::new(),
        exports: vec![ExportBytes::default()],
        data: vec![Vec::new()],
    }
    .bytes();
    Package::from_bytes(&bytes).unwrap()
}

fn saved(version: u16, mut sector: TerrainSector) -> Vec<u8> {
    let mut saver = Saver::new(version, 29);
    sector.serialize(&mut saver).unwrap();
    saver.into_bytes()
}

/// Reads a sector from all of `bytes`, checking that fewer won't do.
fn loaded(version: u16, bytes: &[u8]) -> TerrainSector {
    let package = package(version);
    for len in 0..bytes.len() {
        let mut loader = Loader::new(&package, &bytes[..len]);
        assert!(
            TerrainSector::default().serialize(&mut loader).is_err(),
            "{} bytes",
            len
        );
    }
    let mut loader = Loader::new(&package, bytes);
    let mut sector = TerrainSector::default();
    sector.serialize(&mut loader).unwrap();
    assert_eq!(loader.pos(), bytes.len());
    sector
}

fn v(x: f32, y: f32, z: f32) -> Vector {
    Vector { x, y, z }
}

fn sector(version: u16) -> TerrainSector {
    let corners = [
        v(0.0, 0.0, 0.0),
        v(16.0, 0.0, 0.0),
        v(0.0, 16.0, 0.0),
        v(16.0, 16.0, 0.0),
        v(0.0, 0.0, -8.0),
        v(16.0, 0.0, 8.0),
        v(0.0, 16.0, 0.0),
        v(16.0, 16.0, 0.0),
    ];
    TerrainSector {
        old_bounds: (version < TERRAIN_SECTOR_PRIMITIVE_VERSION).then(|| {
            (
                BoundingBox::default(),
                Sphere {
                    center: v(0.0, 0.0, 0.0),
                    radius: (version >= SPHERE_RADIUS_VERSION).then_some(1.0),
                },
            )
        }),
        info: ObjectRef::Export(0),
        quads_x: 16,
        quads_y: 16,
        offset_x: 32,
        offset_y: 0,
        bounds: if version < TERRAIN_SECTOR_BOX_VERSION {
            TerrainSectorBounds::Corners(corners)
        } else {
            TerrainSectorBounds::Box(BoundingBox {
                min: v(0.0, 0.0, -8.0),
                max: v(16.0, 16.0, 8.0),
                is_valid: 1,
            })
        },
        light_infos: vec![TerrainSectorLightInfo {
            light: ObjectRef::Export(0),
            visibility_bitmap: vec![0xFF, 0x01],
        }],
        old_stream: (version < TERRAIN_SECTOR_STREAM_VERSION).then_some(ObjectRef::Null),
        old_colors: (version < TERRAIN_SECTOR_BOX_VERSION).then(ColorStream::default),
    }
}

#[test]
fn sectors_at_each_version() {
    for version in [
        TERRAIN_SECTOR_STREAM_VERSION - 1,
        TERRAIN_SECTOR_PRIMITIVE_VERSION - 1,
        TERRAIN_SECTOR_PRIMITIVE_VERSION,
        TERRAIN_SECTOR_BOX_VERSION,
        128,
    ] {
        let sector = sector(version);
        assert_eq!(
            loaded(version, &saved(version, sector.clone())),
            sector,
            "{}",
            version
        );
    }
}

#[test]
fn old_bounds_are_a_box_around_their_corners() {
    let old = sector(TERRAIN_SECTOR_BOX_VERSION - 1);
    assert_eq!(
        old.bounds.bounding_box(),
        BoundingBox {
            min: v(0.0, 0.0, -8.0),
            max: v(16.0, 16.0, 8.0),
            is_valid: 1,
        }
    );
    let new = sector(128);
    assert_eq!(new.bounds.bounding_box(), old.bounds.bounding_box());
}

#[test]
fn bounds_of_the_other_form_are_written_as_zeros() {
    let mut old = sector(TERRAIN_SECTOR_BOX_VERSION - 1);
    old.old_colors = None;
    let read = loaded(128, &saved(128, old));
    assert_eq!(
        read.bounds,
        TerrainSectorBounds::Box(BoundingBox::default())
    );
    let mut new = sector(128);
    new.old_colors = Some(ColorStream::default());
    let version = TERRAIN_SECTOR_BOX_VERSION - 1;
    let read = loaded(version, &saved(version, new));
    assert_eq!(
        read.bounds,
        TerrainSectorBounds::Corners([v(0.0, 0.0, 0.0); 8])
    );
}
