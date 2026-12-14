//! Skeletal meshes and their animations.

mod common;

use common::{ExportBytes, PackageBytes, SummaryBytes, name};
use usagi_pkg::archive::{Archive, LazyArray, Loader, NameRef, Saver, Serialize};
use usagi_pkg::*;

/// A package at `version` whose names are `None` and `Bone`, with one
/// export, which can be referred to.
fn package(version: u16) -> Package {
    let bytes = PackageBytes {
        summary: SummaryBytes {
            file_version: u32::from(version) | 29 << 16,
            ..SummaryBytes::default()
        },
        names: vec![name("None"), name("Bone")],
        imports: Vec::new(),
        exports: vec![ExportBytes::default()],
        data: vec![Vec::new()],
    }
    .bytes();
    Package::from_bytes(&bytes).unwrap()
}

/// Writes `value` as if at `file_offset` in the file.
fn saved<T: Serialize>(package: &Package, mut value: T, file_offset: usize) -> Vec<u8> {
    let summary = &package.summary;
    let mut saver = Saver::new(summary.version(), summary.licensee_version()).at(file_offset);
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

/// Writes and reads back `value` at `version`, which must give it back.
fn round_trip<T: Serialize + Clone + PartialEq + std::fmt::Debug>(version: u16, value: &T) {
    let package = package(version);
    let bytes = saved(&package, value.clone(), 100);
    assert_eq!(
        &loaded::<T>(&package, &bytes, 100),
        value,
        "version {}",
        version
    );
}

fn v(x: f32, y: f32, z: f32) -> Vector {
    Vector { x, y, z }
}

fn lazy<T>(seek_pos: Option<i32>, items: Vec<T>) -> LazyArray<T> {
    LazyArray { seek_pos, items }
}

/// A LOD mesh at `internal_version`, in a package at `version`.
fn lod_mesh(version: u16, internal_version: i32) -> LodMesh {
    LodMesh {
        primitive: Primitive {
            bounding_box: BoundingBox {
                min: v(-1.0, -2.0, -3.0),
                max: v(1.0, 2.0, 3.0),
                is_valid: 1,
            },
            bounding_sphere: Sphere {
                center: v(0.0, 0.0, 0.0),
                radius: (version >= SPHERE_RADIUS_VERSION).then_some(4.0),
            },
        },
        internal_version,
        model_verts: 3,
        verts: vec![0x1234_5678],
        materials: vec![ObjectRef::Export(0), ObjectRef::Null],
        scale: v(1.0, 1.0, 1.0),
        origin: v(0.0, 0.0, -10.0),
        rot_origin: Rotator {
            pitch: 0,
            yaw: 16384,
            roll: 0,
        },
        face_level: vec![0],
        faces: vec![MeshFace {
            wedges: [0, 1, 2],
            material: 0,
        }],
        collapse_wedge_thus: vec![0, 1, 2],
        wedges: vec![MeshWedge {
            vertex: 0,
            uv: MeshUv { u: 0.5, v: 0.25 },
        }],
        mesh_materials: vec![MeshMaterial {
            poly_flags: 0x100,
            material: 0,
        }],
        mesh_scale_max: 1.0,
        lod_hysteresis: 0.1,
        lod_strength: 1.0,
        lod_min_verts: 10,
        lod_morph: 0.3,
        lod_z_displace: 0.0,
        impostor: (internal_version >= 3).then(|| {
            (
                1,
                ImpostorProps {
                    material: ObjectRef::Export(0),
                    color: Color {
                        r: 1,
                        g: 2,
                        b: 3,
                        a: 4,
                    },
                    space_mode: 1,
                    ..ImpostorProps::default()
                },
            )
        }),
        skin_tesselation_factor: (internal_version >= 4).then_some(2.0),
    }
}

/// A skeletal mesh at `version`, with two bones, a tag, a LOD model and
/// collision as the version has it.
fn skeletal_mesh(version: u16) -> SkeletalMesh {
    let bone = |name: i32, parent: i32| MeshBone {
        name: NameRef(name),
        flags: 0,
        position: JointPos {
            orientation: Quat {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                w: 1.0,
            },
            position: v(0.0, 0.0, 8.0),
            length: 8.0,
            sizes: [1.0, 2.0, 3.0],
        },
        num_children: 1 - parent,
        parent,
    };
    let section = SkelMeshSection {
        material: 0,
        total_faces: 1,
        ..SkelMeshSection::default()
    };
    let model = StaticLodModel {
        skinning_stream: vec![7],
        smooth_verts: vec![SkinPoint {
            point: v(1.0, 0.0, 0.0),
            normal: 0x3FF,
        }],
        smooth_stream_wedges: 3,
        smooth_sections: vec![section],
        rigid_sections: Vec::new(),
        smooth_index_buffer: RawIndexBuffer {
            indices: vec![0, 1, 2],
            revision: 1,
        },
        rigid_index_buffer: RawIndexBuffer::default(),
        rigid_vertex_stream: SkinVertexStream {
            revision: 1,
            partial: 0,
            stream_callback: 1,
            vertices: vec![AnimMeshVertex {
                position: v(0.0, 1.0, 0.0),
                normal: v(0.0, 0.0, 1.0),
                u: 0.0,
                v: 1.0,
            }],
        },
        influences: lazy(
            None,
            vec![VertInfluence {
                weight: 1.0,
                vertex: 0,
                bone: 1,
            }],
        ),
        wedges: lazy(None, Vec::new()),
        faces: lazy(
            None,
            vec![MeshFace {
                wedges: [0, 1, 2],
                material: 0,
            }],
        ),
        points: lazy(None, vec![v(1.0, 2.0, 3.0)]),
        display_factor: 1.0,
        lod_hysteresis: 0.02,
        dup_vert_count: 0,
        max_influences: 2,
        unique_subset: 0,
        use_smoothing: 1,
    };
    let block_karma = (version >= BONE_BLOCK_KARMA_VERSION).then_some(1);
    let block_extent = (version >= BONE_BLOCK_EXTENT_VERSION).then_some((1, 0));
    SkeletalMesh {
        lod_mesh: lod_mesh(version, 4),
        points: vec![v(1.0, 2.0, 3.0)],
        ref_skeleton: vec![bone(1, 0), bone(1, 0)],
        default_anim: ObjectRef::Export(0),
        skeletal_depth: 2,
        multi_blends: vec![WeightIndex {
            point_indices: vec![0, 1],
            weight_base: 0,
        }],
        weights: vec![BoneInfluence {
            weight: 65535,
            bone: 1,
        }],
        tag_aliases: vec![NameRef(1)],
        tag_names: vec![NameRef(1)],
        tag_coords: vec![Coords::default()],
        lod_models: vec![model],
        default_ref_mesh: ObjectRef::Null,
        raw_verts: lazy(None, vec![v(0.0, 0.0, 0.0)]),
        raw_wedges: lazy(None, Vec::new()),
        raw_faces: lazy(
            None,
            vec![Triangle {
                wedges: [0, 1, 2],
                material: 1,
                aux_material: 0,
                smoothing_groups: 1,
            }],
        ),
        raw_influences: lazy(None, Vec::new()),
        raw_collapse_wedges: lazy(None, vec![0, 1]),
        raw_face_level: lazy(None, vec![0]),
        authentication_key: (version >= MESH_AUTHENTICATION_VERSION).then_some(0xDEAD),
        collision: (version >= MESH_COLLISION_VERSION).then(|| MeshCollision {
            k_physics_props: ObjectRef::Null,
            spheres: vec![BoneShape {
                bone: NameRef(1),
                offset: v(0.0, 0.0, 1.0),
                size: 5.0,
                block_karma,
                block_extent,
            }],
            boxes: vec![BoneShape {
                bone: NameRef(1),
                offset: v(0.0, 0.0, 0.0),
                size: v(1.0, 2.0, 3.0),
                block_karma,
                block_extent,
            }],
            box_models: vec![ObjectRef::Export(0)],
            static_mesh: (version >= MESH_COLLISION_STATIC_MESH_VERSION)
                .then_some(ObjectRef::Export(0)),
        }),
    }
}

/// The seek positions a mesh gets when saved at 100 in a package at
/// `version`, so that it compares equal when read back.
fn with_seek_positions(version: u16, mut mesh: SkeletalMesh) -> SkeletalMesh {
    let package = package(version);
    let bytes = saved(&package, mesh.clone(), 100);
    let read: SkeletalMesh = {
        let mut loader = Loader::new(&package, &bytes).at(100);
        let mut read = SkeletalMesh::default();
        read.serialize(&mut loader).unwrap();
        read
    };
    mesh.lod_models = read.lod_models.clone();
    mesh.raw_verts.seek_pos = read.raw_verts.seek_pos;
    mesh.raw_wedges.seek_pos = read.raw_wedges.seek_pos;
    mesh.raw_faces.seek_pos = read.raw_faces.seek_pos;
    mesh.raw_influences.seek_pos = read.raw_influences.seek_pos;
    mesh.raw_collapse_wedges.seek_pos = read.raw_collapse_wedges.seek_pos;
    mesh.raw_face_level.seek_pos = read.raw_face_level.seek_pos;
    mesh
}

#[test]
fn skeletal_meshes_at_each_version() {
    for version in [
        SPHERE_RADIUS_VERSION - 1,
        MESH_AUTHENTICATION_VERSION - 1,
        MESH_AUTHENTICATION_VERSION,
        MESH_COLLISION_VERSION,
        BONE_BLOCK_KARMA_VERSION,
        BONE_BLOCK_EXTENT_VERSION,
        MESH_COLLISION_STATIC_MESH_VERSION,
        128,
    ] {
        let mesh = with_seek_positions(version, skeletal_mesh(version));
        round_trip(version, &mesh);
    }
    // A lazy array's seek position is where it ends in the file; before
    // version 62 there's none.
    let mesh = with_seek_positions(128, skeletal_mesh(128));
    let seek = mesh.raw_face_level.seek_pos.unwrap();
    assert!(seek > 100);
    let old = with_seek_positions(61, skeletal_mesh(61));
    assert_eq!(old.raw_face_level.seek_pos, None);
}

#[test]
fn lod_meshes_by_internal_version() {
    for internal in [2, 3, 4] {
        round_trip(128, &lod_mesh(128, internal));
    }
    // Older ones aren't read.
    let package = package(128);
    let mut old = lod_mesh(128, 4);
    old.internal_version = 1;
    let mut saver = Saver::new(128, 29);
    let error = old.clone().serialize(&mut saver).unwrap_err();
    assert!(
        matches!(&error, Error::InvalidData { reason, .. } if reason.contains("internal version 2"))
    );
    // The bytes as far as the version: refused when reading too.
    let mut bytes = saved(&package, old.primitive, 0);
    bytes.extend(1i32.to_le_bytes());
    let mut loader = Loader::new(&package, &bytes);
    assert!(LodMesh::default().serialize(&mut loader).is_err());
}

#[test]
fn a_lazy_array_ends_at_its_seek_position() {
    let package = package(128);
    // SeekPos past the array: the reader skips to it.
    let mut bytes = saved(&package, lazy(None, vec![1u16, 2]), 0);
    let seek = i32::from_le_bytes(bytes[..4].try_into().unwrap()) + 2;
    bytes[..4].copy_from_slice(&seek.to_le_bytes());
    bytes.extend([0, 0]);
    let read: LazyArray<u16> = loaded(&package, &bytes, 0);
    assert_eq!(read.items, [1, 2]);
    // Before the array ends: refused.
    let mut bytes = saved(&package, lazy(None, vec![1u16, 2]), 0);
    bytes[..4].copy_from_slice(&2i32.to_le_bytes());
    let mut loader = Loader::new(&package, &bytes);
    assert!(LazyArray::<u16>::default().serialize(&mut loader).is_err());
}

/// An animation at `version`: two bones and a sequence with a notify.
fn animation(version: u16) -> MeshAnimation {
    let track = AnalogTrack {
        flags: 0,
        key_quat: vec![Quat::default()],
        key_pos: vec![v(0.0, 0.0, 0.0)],
        key_time: vec![0.0],
    };
    MeshAnimation {
        internal_version: 1,
        ref_bones: vec![
            NamedBone {
                name: NameRef(1),
                flags: 0,
                parent: 0,
            },
            NamedBone {
                name: NameRef(1),
                flags: 0,
                parent: 0,
            },
        ],
        moves: vec![MotionChunk {
            root_speed: v(0.0, 0.0, 0.0),
            track_time: 10.0,
            start_bone: 0,
            flags: 0,
            bone_indices: vec![0, 1],
            anim_tracks: vec![track.clone(), track.clone()],
            root_track: AnalogTrack::default(),
        }],
        sequences: vec![AnimSeq {
            bookmark: (version >= ANIM_BOOKMARK_VERSION).then_some(0.5),
            name: NameRef(1),
            groups: vec![NameRef(1)],
            start_frame: 0,
            num_frames: 10,
            notifies: vec![AnimNotify {
                time: 0.5,
                function: NameRef(0),
                object: (version >= ANIM_NOTIFY_OBJECT_VERSION).then_some(ObjectRef::Export(0)),
            }],
            rate: 30.0,
        }],
    }
}

#[test]
fn animations_at_each_version() {
    for version in [
        ANIM_NOTIFY_OBJECT_VERSION - 1,
        ANIM_NOTIFY_OBJECT_VERSION,
        ANIM_BOOKMARK_VERSION,
        128,
    ] {
        round_trip(version, &animation(version));
    }
}

/// An element that's a byte, or that can't be written: one type that
/// takes every way through a lazy array.
#[derive(Debug, Clone, Default, PartialEq)]
struct Element {
    value: u8,
    unwritable: bool,
}

impl Serialize for Element {
    fn serialize(&mut self, ar: &mut dyn Archive) -> usagi_pkg::Result<()> {
        if self.unwritable {
            return Err(Error::InvalidData {
                offset: 0,
                reason: "unwritable".to_string(),
            });
        }
        ar.u8(&mut self.value, "element")
    }
}

impl usagi_pkg::archive::LazyItem for Element {}

#[test]
fn every_way_through_a_lazy_array() {
    let element = |value| Element {
        value,
        unwritable: false,
    };
    // Before version 62, no seek position; from it, one.
    let old = lazy(None, vec![element(1), element(2)]);
    round_trip(61, &old);
    let package = package(128);
    let bytes = saved(&package, old.clone(), 10);
    let read: LazyArray<Element> = loaded(&package, &bytes, 10);
    assert_eq!(read.items, old.items);
    assert_eq!(read.seek_pos, Some(10 + bytes.len() as i32));
    // A seek position before the array's end.
    let mut early = bytes.clone();
    early[..4].copy_from_slice(&0i32.to_le_bytes());
    let mut loader = Loader::new(&package, &early).at(10);
    assert!(
        LazyArray::<Element>::default()
            .serialize(&mut loader)
            .is_err()
    );
    // One past the end of the data: it can't be skipped to.
    let mut beyond = bytes.clone();
    beyond[..4].copy_from_slice(&1000i32.to_le_bytes());
    let mut loader = Loader::new(&package, &beyond).at(10);
    assert!(
        LazyArray::<Element>::default()
            .serialize(&mut loader)
            .is_err()
    );
    // An element that can't be written.
    let mut unwritable = lazy(
        None,
        vec![Element {
            value: 0,
            unwritable: true,
        }],
    );
    let mut saver = Saver::new(128, 29);
    assert!(unwritable.serialize(&mut saver).is_err());
}

#[test]
fn arrays_of_plain_values() {
    round_trip(128, &vec![1u8, 2, 3]);
    round_trip(128, &vec![1u16, 2]);
    round_trip(128, &vec![-1i32, 7]);
    round_trip(128, &vec![1.5f32]);
    round_trip(128, &vec![0xFFFF_FFFFu32]);
}
