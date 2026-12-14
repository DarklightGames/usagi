//! Static meshes, their instances, convex volumes and vertex-animated
//! meshes.

mod common;

use common::{ExportBytes, PackageBytes, SummaryBytes, name};
use usagi_pkg::archive::{Archive, LazyArray, Loader, NameRef, Saver, Serialize};
use usagi_pkg::*;

fn package(version: u16, licensee: u16) -> Package {
    let bytes = PackageBytes {
        summary: SummaryBytes {
            file_version: u32::from(version) | u32::from(licensee) << 16,
            ..SummaryBytes::default()
        },
        names: vec![name("None"), name("Idle")],
        imports: Vec::new(),
        exports: vec![ExportBytes::default()],
        data: vec![Vec::new()],
    }
    .bytes();
    Package::from_bytes(&bytes).unwrap()
}

fn saved<T: Serialize>(version: u16, licensee: u16, mut value: T) -> Vec<u8> {
    let mut saver = Saver::new(version, licensee).at(100);
    value.serialize(&mut saver).unwrap();
    saver.into_bytes()
}

/// Reads a `T` from all of `bytes` at 100 in the file, checking that fewer
/// won't do.
fn loaded<T: Serialize + std::fmt::Debug>(package: &Package, bytes: &[u8]) -> T {
    for len in 0..bytes.len() {
        let mut loader = Loader::new(package, &bytes[..len]).at(100);
        assert!(
            T::default().serialize(&mut loader).is_err(),
            "{} bytes",
            len
        );
    }
    let mut loader = Loader::new(package, bytes).at(100);
    let mut value = T::default();
    value.serialize(&mut loader).unwrap();
    assert_eq!(loader.pos(), bytes.len(), "{:?}", value);
    value
}

/// Writes `value` and reads it back, which must give it back.
fn round_trip<T: Serialize + Clone + PartialEq + std::fmt::Debug>(
    version: u16,
    licensee: u16,
    value: &T,
) {
    let package = package(version, licensee);
    let bytes = saved(version, licensee, value.clone());
    assert_eq!(&loaded::<T>(&package, &bytes), value);
}

/// A primitive's bounds as stored from version 62: its sphere has a radius.
fn primitive() -> Primitive {
    Primitive {
        bounding_sphere: Sphere {
            radius: Some(0.0),
            ..Sphere::default()
        },
        ..Primitive::default()
    }
}

fn v(x: f32, y: f32, z: f32) -> Vector {
    Vector { x, y, z }
}

fn triangle(num_uvs: i32) -> StaticMeshTriangle {
    StaticMeshTriangle {
        vertices: [v(0.0, 0.0, 0.0), v(1.0, 0.0, 0.0), v(0.0, 1.0, 0.0)],
        num_uvs,
        uvs: vec![[MeshUv { u: 0.5, v: 0.25 }; 3]; usize::try_from(num_uvs).unwrap_or(0)],
        colors: [Color::default(); 3],
        material: 1,
        smoothing_mask: 1,
    }
}

/// A static mesh at licensee `licensee`, with its raw triangles' seek
/// position as it'll be when it's saved at 100.
fn static_mesh(licensee: u16) -> StaticMesh {
    let mut mesh = StaticMesh {
        sections: vec![StaticMeshSection {
            is_strip: 0,
            first_index: 0,
            min_vertex_index: 0,
            max_vertex_index: 2,
            num_triangles: 1,
            num_primitives: 1,
        }],
        vertex_stream: StaticMeshVertexStream {
            vertices: vec![StaticMeshVertex::default(); 3],
            revision: 1,
        },
        color_stream: ColorStream {
            colors: vec![Color::default()],
            revision: 1,
        },
        uv_streams: vec![UvStream {
            uvs: vec![MeshUv::default(); 3],
            coordinate_index: 0,
            revision: 1,
        }],
        index_buffer: RawIndexBuffer {
            indices: vec![0, 1, 2],
            revision: 1,
        },
        collision_model: ObjectRef::Export(0),
        kdop_tree: KDopTree {
            nodes: vec![KDopNode {
                min: [0.0; 3],
                max: [1.0; 3],
                is_leaf: 1,
                values: [1, 0],
            }],
            triangles: vec![KDopTriangle {
                vertices: [0, 1, 2],
                material: 0,
            }],
        },
        raw_triangles: LazyArray {
            seek_pos: None,
            items: vec![triangle(2), triangle(-1)],
        },
        internal_version: 7,
        smoothing_threshold: (licensee == SMOOTHING_THRESHOLD_LICENSEE).then_some(0.5),
        max_smoothing_angles: (licensee > SMOOTHING_THRESHOLD_LICENSEE).then(|| vec![45.0]),
        k_physics_props: ObjectRef::Export(0),
        authentication_key: 0xBEEF,
        primitive: primitive(),
        ..StaticMesh::default()
    };
    let package = package(128, licensee);
    let bytes = saved(128, licensee, mesh.clone());
    let mut loader = Loader::new(&package, &bytes).at(100);
    let mut read = StaticMesh::default();
    read.serialize(&mut loader).unwrap();
    mesh.raw_triangles.seek_pos = read.raw_triangles.seek_pos;
    mesh
}

#[test]
fn static_meshes_by_licensee() {
    for licensee in [0, SMOOTHING_THRESHOLD_LICENSEE, 29] {
        round_trip(128, licensee, &static_mesh(licensee));
    }
}

#[test]
fn what_isnt_read() {
    // Each class before its first version that's read.
    let old = package(STATIC_MESH_MIN_VERSION - 1, 29);
    let mut loader = Loader::new(&old, &[0; 8]);
    let error = StaticMesh::default().serialize(&mut loader).unwrap_err();
    assert!(
        matches!(&error, Error::InvalidData { reason, .. } if reason.contains("static meshes before version 126"))
    );
    let old = package(STATIC_MESH_INSTANCE_MIN_VERSION - 1, 29);
    let mut loader = Loader::new(&old, &[0; 8]);
    assert!(
        StaticMeshInstance::default()
            .serialize(&mut loader)
            .is_err()
    );
    // A triangle with more UV channels than it has room for: refused when
    // reading and when writing.
    let package = package(128, 29);
    // Three vertices, then the count.
    let mut bytes = Vec::new();
    for _ in 0..9 {
        bytes.extend(0f32.to_le_bytes());
    }
    bytes.extend(9i32.to_le_bytes());
    let mut loader = Loader::new(&package, &bytes);
    let error = StaticMeshTriangle::default()
        .serialize(&mut loader)
        .unwrap_err();
    assert!(
        matches!(&error, Error::InvalidData { offset: 36, reason } if reason.contains("9 UV channels"))
    );
    let mut saver = Saver::new(128, 29);
    assert!(triangle(9).serialize(&mut saver).is_err());
}

#[test]
fn static_mesh_instances() {
    round_trip(
        128,
        29,
        &StaticMeshInstance {
            color_stream: ColorStream {
                colors: vec![Color::default(); 2],
                revision: 3,
            },
            lights: vec![StaticMeshLightInfo {
                light: ObjectRef::Export(0),
                visibility_bits: vec![0b101],
                applied: 1,
            }],
        },
    );
}

#[test]
fn convex_volumes() {
    round_trip(
        128,
        29,
        &ConvexVolume {
            faces: vec![ConvexVolumeFace {
                plane: Plane {
                    normal: v(0.0, 0.0, 1.0),
                    w: 8.0,
                },
                vertices: vec![v(0.0, 0.0, 8.0); 3],
            }],
            edges: vec![ConvexVolumeEdge {
                faces: [0, 1],
                vertices: [0, 2],
            }],
            primitive: primitive(),
            ..ConvexVolume::default()
        },
    );
}

#[test]
fn vert_meshes() {
    round_trip(
        128,
        29,
        &VertMesh {
            lod_mesh: LodMesh {
                internal_version: 4,
                impostor: Some((0, ImpostorProps::default())),
                skin_tesselation_factor: Some(0.0),
                primitive: Primitive {
                    bounding_sphere: Sphere {
                        radius: Some(1.0),
                        ..Sphere::default()
                    },
                    ..Primitive::default()
                },
                ..LodMesh::default()
            },
            vertex_stream: AnimMeshVertexStream {
                vertices: vec![AnimMeshVertex::default()],
                revision: 1,
            },
            anim_verts: vec![1, 2, 3, 4],
            frame_keys: vec![0.0, 0.5],
            sequences: vec![AnimSeq {
                bookmark: Some(0.0),
                name: NameRef(1),
                groups: Vec::new(),
                start_frame: 0,
                num_frames: 2,
                notifies: Vec::new(),
                rate: 10.0,
            }],
            anim_normals: vec![0; 4],
            frame_verts: 2,
            anim_frames: 2,
            bounding_boxes: vec![BoundingBox::default(); 2],
            bounding_spheres: vec![
                Sphere {
                    radius: Some(1.0),
                    ..Sphere::default()
                };
                2
            ],
        },
    );
}
