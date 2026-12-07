//! Karma physics properties: `KMeshProps`.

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

/// Writes and reads back `value` at `version`, checking that fewer bytes
/// won't do.
fn round_trip(version: u16, value: &KMeshProps) {
    let package = package(version);
    let mut saver = Saver::new(version, 29);
    value.clone().serialize(&mut saver).unwrap();
    let bytes = saver.into_bytes();
    for len in 0..bytes.len() {
        let mut loader = Loader::new(&package, &bytes[..len]);
        assert!(
            KMeshProps::default().serialize(&mut loader).is_err(),
            "{} bytes",
            len
        );
    }
    let mut loader = Loader::new(&package, &bytes);
    let mut read = KMeshProps::default();
    read.serialize(&mut loader).unwrap();
    assert_eq!(loader.pos(), bytes.len());
    assert_eq!(&read, value, "version {}", version);
}

/// A transform that moves its origin to (x, y, z).
fn at(x: f32, y: f32, z: f32) -> Matrix {
    let mut m = [0.0; 16];
    m[0] = 1.0;
    m[5] = 1.0;
    m[10] = 1.0;
    m[15] = 1.0;
    m[12] = x;
    m[13] = y;
    m[14] = z;
    Matrix(m)
}

fn props(version: u16) -> KMeshProps {
    let sphere = KSphere {
        transform: at(0.0, 0.0, 1.0),
        radius: 2.0,
    };
    KMeshProps {
        inertia_tensor: [1.0, 0.0, 0.0, 2.0, 0.0, 3.0],
        com_offset: Vector {
            x: 0.0,
            y: 0.0,
            z: -4.0,
        },
        geometry: KAggregateGeom {
            old_spheres: (version < KARMA_CONVEX_VERSION).then(|| vec![sphere, sphere]),
            spheres: vec![sphere],
            boxes: vec![KBox {
                transform: at(1.0, 2.0, 3.0),
                x: 4.0,
                y: 5.0,
                z: 6.0,
            }],
            cylinders: vec![KCylinder {
                transform: at(0.0, 0.0, 0.0),
                radius: 1.0,
                height: 8.0,
            }],
            convex: (version >= KARMA_CONVEX_VERSION).then(|| {
                vec![KConvex {
                    transform: at(0.0, 0.0, 0.0),
                    vertices: vec![Vector::default(); 4],
                }]
            }),
        },
    }
}

#[test]
fn karma_properties_at_each_version() {
    for version in [KARMA_CONVEX_VERSION - 1, KARMA_CONVEX_VERSION, 128] {
        round_trip(version, &props(version));
    }
}

#[test]
fn a_transforms_origin() {
    assert_eq!(
        at(1.0, 2.0, 3.0).origin(),
        Vector {
            x: 1.0,
            y: 2.0,
            z: 3.0
        }
    );
}
