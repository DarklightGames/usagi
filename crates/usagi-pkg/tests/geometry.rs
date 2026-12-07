//! Brushes' polygons: `Polys` and `Poly`.

mod common;

use common::{ExportBytes, PackageBytes, SummaryBytes, index, name};
use usagi_pkg::archive::{Archive, Loader, NameRef, Saver, Serialize};
use usagi_pkg::{
    Error, ObjectRef, POLY_LIGHT_MAP_SCALE_VERSION, POLY_MAX_VERTICES, POLY_PAN_VERSION, Package,
    Poly, Polys, Vector,
};

/// A package at `version` whose names are `None` and `Wall`, with one
/// export, which polygons can refer to.
fn package(version: u32) -> Package {
    let bytes = PackageBytes {
        summary: SummaryBytes {
            file_version: version | 29 << 16,
            ..SummaryBytes::default()
        },
        names: vec![name("None"), name("Wall")],
        imports: Vec::new(),
        exports: vec![ExportBytes::default()],
        data: vec![Vec::new()],
    }
    .bytes();
    Package::from_bytes(&bytes).unwrap()
}

fn saved<T: Serialize>(package: &Package, mut value: T) -> Vec<u8> {
    let summary = &package.summary;
    let mut saver = Saver::new(summary.version(), summary.licensee_version());
    value.serialize(&mut saver).unwrap();
    saver.into_bytes()
}

/// Reads a `T` from all of `bytes`, checking that fewer won't do.
fn loaded<T: Serialize + std::fmt::Debug>(package: &Package, bytes: &[u8]) -> T {
    for len in 0..bytes.len() {
        let mut loader = Loader::new(package, &bytes[..len]);
        assert!(
            T::default().serialize(&mut loader).is_err(),
            "{} bytes",
            len
        );
    }
    let mut loader = Loader::new(package, bytes);
    let mut value = T::default();
    value.serialize(&mut loader).unwrap();
    assert_eq!(loader.pos(), bytes.len(), "{:?}", value);
    value
}

fn v(x: f32, y: f32, z: f32) -> Vector {
    Vector { x, y, z }
}

/// A quad, as stored at `version`.
fn quad(version: u16) -> Poly {
    Poly {
        num_vertices: 4,
        base: v(0.0, 0.0, 0.0),
        normal: v(0.0, 0.0, 1.0),
        texture_u: v(1.0, 0.0, 0.0),
        texture_v: v(0.0, 1.0, 0.0),
        vertices: vec![
            v(0.0, 0.0, 0.0),
            v(64.0, 0.0, 0.0),
            v(64.0, 64.0, 0.0),
            v(0.0, 64.0, 0.0),
        ],
        flags: 0x0000_0100,
        actor: ObjectRef::Export(0),
        material: ObjectRef::Null,
        item_name: NameRef(1),
        link: 3,
        brush_poly: -1,
        pan: (version < POLY_PAN_VERSION).then_some((2, 0xFFFE)),
        light_map_scale: (version >= POLY_LIGHT_MAP_SCALE_VERSION).then_some(16.0),
    }
}

#[test]
fn polygons_at_each_version() {
    for version in [POLY_PAN_VERSION - 1, POLY_LIGHT_MAP_SCALE_VERSION - 1, 128] {
        let package = package(u32::from(version));
        let polys = Polys {
            max: 2,
            polys: vec![quad(version), quad(version)],
        };
        let bytes = saved(&package, polys.clone());
        assert_eq!(
            loaded::<Polys>(&package, &bytes),
            polys,
            "version {}",
            version
        );
    }
}

#[test]
fn panning_moves_an_old_polygons_base() {
    let old = quad(POLY_PAN_VERSION - 1);
    // Panned 2 along U and -2 along V, with unit axes.
    assert_eq!(old.loaded_base(), v(-2.0, 2.0, 0.0));
    // Longer axes move it less: by the panning over the length squared.
    let mut scaled = old.clone();
    scaled.texture_u = v(2.0, 0.0, 0.0);
    assert_eq!(scaled.loaded_base(), v(-1.0, 2.0, 0.0));
    // A newer one has none.
    let new = quad(128);
    assert_eq!(new.loaded_base(), new.base);
}

#[test]
fn counts_the_engine_rejects_or_accepts() {
    let package = package(128);
    // More vertices than a polygon has room for: refused when reading,
    // and when writing.
    let bytes = [
        1i32.to_le_bytes().to_vec(),
        1i32.to_le_bytes().to_vec(),
        index(17),
    ]
    .concat();
    let mut loader = Loader::new(&package, &bytes);
    let error = Polys::default().serialize(&mut loader).unwrap_err();
    assert!(
        matches!(&error, Error::InvalidData { offset: 8, reason } if reason.contains("17 vertices")),
        "{:?}",
        error
    );
    let mut big = quad(128);
    big.num_vertices = POLY_MAX_VERTICES as i32 + 1;
    let mut saver = Saver::new(128, 29);
    let mut polys = Polys {
        max: 1,
        polys: vec![big],
    };
    assert!(polys.serialize(&mut saver).is_err());
    // A negative number of vertices: none are read, and it's kept.
    let mut none = quad(128);
    none.num_vertices = -3;
    none.vertices = Vec::new();
    let polys = Polys {
        max: 1,
        polys: vec![none],
    };
    let bytes = saved(&package, polys.clone());
    assert_eq!(loaded::<Polys>(&package, &bytes), polys);
    // A negative number of polygons.
    let bytes = [(-1i32).to_le_bytes(), 0i32.to_le_bytes()].concat();
    let mut loader = Loader::new(&package, &bytes);
    let error = Polys::default().serialize(&mut loader).unwrap_err();
    assert!(matches!(&error, Error::InvalidData { offset: 0, reason } if reason == "-1 polygons"));
    // A huge number, with nothing after it: it fails when the data runs
    // out, without allocating for it.
    let bytes = [i32::MAX.to_le_bytes(), 0i32.to_le_bytes()].concat();
    let mut loader = Loader::new(&package, &bytes);
    assert!(Polys::default().serialize(&mut loader).is_err());
}
