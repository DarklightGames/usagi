//! A brush's or a level's BSP: `Model`.

mod common;

use common::{ExportBytes, PackageBytes, SummaryBytes, name};
use usagi_pkg::archive::{Archive, LazyArray, Loader, Saver, Serialize};
use usagi_pkg::*;

/// A package at `version` with one export, which can be referred to.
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

fn saved<T: Serialize>(version: u16, mut value: T, file_offset: usize) -> Vec<u8> {
    let mut saver = Saver::new(version, 29).at(file_offset);
    value.serialize(&mut saver).unwrap();
    saver.into_bytes()
}

/// Reads a `T` from all of `bytes` at `file_offset`, checking that fewer
/// won't do.
fn loaded<T: Serialize + std::fmt::Debug>(
    package: &Package,
    bytes: &[u8],
    file_offset: usize,
) -> T {
    for len in 0..bytes.len() {
        let mut loader = Loader::new(package, &bytes[..len]).at(file_offset);
        assert!(
            T::default().serialize(&mut loader).is_err(),
            "{} bytes",
            len
        );
    }
    let mut loader = Loader::new(package, bytes).at(file_offset);
    let mut value = T::default();
    value.serialize(&mut loader).unwrap();
    assert_eq!(loader.pos(), bytes.len(), "{:?}", value);
    value
}

fn v(x: f32, y: f32, z: f32) -> Vector {
    Vector { x, y, z }
}

/// A model at `version` with one of everything, and its light map
/// texture's seek positions as they'll be when it's saved at 100.
fn model(version: u16) -> Model {
    let sphere = Sphere {
        center: v(1.0, 2.0, 3.0),
        radius: Some(4.0),
    };
    let plane = Plane {
        normal: v(0.0, 0.0, 1.0),
        w: 16.0,
    };
    let mut model = Model {
        primitive: Primitive {
            bounding_box: BoundingBox {
                min: v(-1.0, -1.0, -1.0),
                max: v(1.0, 1.0, 1.0),
                is_valid: 1,
            },
            bounding_sphere: sphere,
        },
        vectors: vec![v(1.0, 0.0, 0.0)],
        points: vec![v(0.0, 0.0, 0.0), v(64.0, 0.0, 0.0)],
        nodes: vec![BspNode {
            plane,
            zone_mask: 0b11,
            flags: 1,
            vert_pool: Index(0),
            surf: Index(0),
            children: [Index(-1), Index(-1), Index(-1)],
            collision_bound: Index(0),
            render_bound: Index(-1),
            exclusive_sphere: sphere,
            inclusive_sphere: (version < NODE_INCLUSIVE_SPHERE_VERSION).then_some(sphere),
            zones: [0, 1],
            num_vertices: 3,
            leaves: [-1, 0],
            section: 0,
            first_vertex: 0,
            light_map: -1,
        }],
        surfs: vec![BspSurf {
            material: ObjectRef::Export(0),
            poly_flags: 0x400_0000,
            base: Index(0),
            normal: Index(0),
            texture_u: Index(0),
            texture_v: Index(0),
            brush_poly: Index(-1),
            actor: ObjectRef::Null,
            plane,
            light_map_scale: 32.0,
        }],
        verts: vec![Vert {
            vertex: Index(1),
            side: Index(-1),
        }],
        num_shared_sides: 2,
        zones: vec![
            ZoneProperties {
                actor: ObjectRef::Null,
                connectivity: 0b11,
                visibility: 0b11,
                last_render_time: 0.0,
            };
            2
        ],
        polys: ObjectRef::Export(0),
        bounds: vec![BoundingBox::default()],
        leaf_hulls: vec![0, 1],
        leaves: vec![Leaf {
            zone: Index(1),
            permeating: Index(-1),
            volumetric: Index(-1),
            visible_zones: 0b10,
        }],
        lights: vec![ObjectRef::Export(0)],
        root_outside: 1,
        linked: 0,
        sections: vec![BspSection {
            vertices: vec![BspVertex {
                position: v(0.0, 0.0, 0.0),
                u: 0.5,
                v: 0.5,
                u2: 0.0,
                v2: 0.0,
                normal: v(0.0, 0.0, 1.0),
            }],
            revision: 1,
            material: ObjectRef::Export(0),
            num_nodes: 1,
            poly_flags: 0,
            light_map_texture: 0,
        }],
        light_maps: vec![LightMap {
            texture: Index(0),
            surf: Index(0),
            size_x: Index(8),
            size_y: Index(8),
            world_to_light_map: [1.0; 16],
            bitmaps: vec![LightBitmap {
                light: ObjectRef::Export(0),
                bits: vec![0xFF],
                size_x: 8,
                size_y: 1,
                stride: 1,
                max_x: 7,
                ..LightBitmap::default()
            }],
            level: ObjectRef::Null,
            revision: 1,
            ..LightMap::default()
        }],
        light_map_textures: vec![LightMapTexture {
            level: ObjectRef::Null,
            light_maps: vec![0],
            cache_id: 0x1234_5678_9ABC,
            revision: 1,
            static_texture: (version >= LIGHT_MAP_STATIC_TEXTURE_VERSION).then(|| {
                StaticLightMapTexture {
                    data: [
                        LazyArray {
                            seek_pos: None,
                            items: vec![1, 2, 3, 4],
                        },
                        LazyArray {
                            seek_pos: None,
                            items: vec![5],
                        },
                    ],
                    format: 5,
                    width: 2,
                    height: 2,
                    revision: 1,
                }
            }),
        }],
    };
    // The seek positions it's saved with.
    let package = package(version);
    let bytes = saved(version, model.clone(), 100);
    let mut loader = Loader::new(&package, &bytes).at(100);
    let mut read = Model::default();
    read.serialize(&mut loader).unwrap();
    model.light_map_textures = read.light_map_textures;
    model
}

#[test]
fn models_at_each_version() {
    for version in [
        MODEL_MIN_VERSION,
        LIGHT_MAP_STATIC_TEXTURE_VERSION,
        NODE_INCLUSIVE_SPHERE_VERSION - 1,
        NODE_INCLUSIVE_SPHERE_VERSION,
        128,
    ] {
        let model = model(version);
        let package = package(version);
        let bytes = saved(version, model.clone(), 100);
        assert_eq!(
            loaded::<Model>(&package, &bytes, 100),
            model,
            "version {}",
            version
        );
    }
}

#[test]
fn models_that_arent_read() {
    // Before version 110.
    let old = package(MODEL_MIN_VERSION - 1);
    let mut loader = Loader::new(&old, &[0; 64]);
    let error = Model::default().serialize(&mut loader).unwrap_err();
    assert!(matches!(&error, Error::InvalidData { reason, .. } if reason.contains("version 110")));
    // More zones than a model has room for, or fewer than none: the count
    // comes after the primitive, the five arrays and the shared sides.
    let package = package(128);
    let mut bytes = saved(128, Primitive::default(), 0);
    bytes.extend([0; 5]);
    bytes.extend(0i32.to_le_bytes());
    for zones in [MAX_ZONES as i32 + 1, -1] {
        let mut data = bytes.clone();
        data.extend(zones.to_le_bytes());
        let mut loader = Loader::new(&package, &data);
        let error = Model::default().serialize(&mut loader).unwrap_err();
        assert!(
            matches!(&error, Error::InvalidData { reason, .. } if reason.contains("zones, not 0 to 64")),
            "{:?}",
            error
        );
    }
}
