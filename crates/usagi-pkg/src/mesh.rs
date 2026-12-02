//! Skeletal meshes and their animations: the native data of
//! `USkeletalMesh` (after `UPrimitive`'s, `UMesh`'s and `ULodMesh`'s) and
//! `UMeshAnimation` (`Engine/Src/UnSkeletalMesh.cpp`, `UnLodMesh.cpp`,
//! `UnMesh.cpp`, `UnPrim.cpp`; the types in `Engine/Inc/UnSkeletalMesh.h`,
//! `UnLodMesh.h` and `UnAnim.h`).

use crate::archive::{Archive, LazyArray, LazyItem, NameRef, Serialize};
use crate::geometry::{BoundingBox, Coords, Quat, Rotator, Sphere, Vector};
use crate::media::Color;
use crate::{Error, ObjectRef, Result};

/// From this version, an animation sequence starts with its bookmark.
pub const ANIM_BOOKMARK_VERSION: u16 = 115;
/// From this version, an animation notify has its notify object.
pub const ANIM_NOTIFY_OBJECT_VERSION: u16 = 112;
/// From this version, a skeletal mesh has an authentication key.
pub const MESH_AUTHENTICATION_VERSION: u16 = 120;
/// From this version, a skeletal mesh has collision.
pub const MESH_COLLISION_VERSION: u16 = 122;
/// From this version, a bone's collision shape says whether it blocks Karma.
pub const BONE_BLOCK_KARMA_VERSION: u16 = 124;
/// From this version, a bone's collision shape says whether it blocks
/// traces with and without extent.
pub const BONE_BLOCK_EXTENT_VERSION: u16 = 125;
/// From this version, a skeletal mesh has a collision static mesh.
pub const MESH_COLLISION_STATIC_MESH_VERSION: u16 = 127;

/// A `UBOOL`, as stored: 4 bytes.
pub type Bool = u32;

/// Implements [`Serialize`] for a struct by serializing its fields in order.
macro_rules! fields {
    ($t:ty { $($field:ident),* }) => {
        impl Serialize for $t {
            fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
                $(self.$field.serialize(ar)?;)*
                Ok(())
            }
        }
    };
}

/// A `TArray`, serialized as the engine does.
impl<T: Serialize> Serialize for Vec<T> {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        ar.array_of(self, "array")
    }
}

/// `UPrimitive`'s native data: its bounds.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Primitive {
    pub bounding_box: BoundingBox,
    pub bounding_sphere: Sphere,
}
fields!(Primitive {
    bounding_box,
    bounding_sphere
});

/// `FMeshUV`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MeshUv {
    pub u: f32,
    pub v: f32,
}
fields!(MeshUv { u, v });

/// `FMeshWedge`: a vertex with its texture coordinates.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MeshWedge {
    pub vertex: u16,
    pub uv: MeshUv,
}
fields!(MeshWedge { vertex, uv });
impl LazyItem for MeshWedge {}

/// `FMeshFace`: three wedges and a material.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MeshFace {
    pub wedges: [u16; 3],
    pub material: u16,
}

impl Serialize for MeshFace {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        for wedge in &mut self.wedges {
            ar.u16(wedge, "mesh face")?;
        }
        ar.u16(&mut self.material, "mesh face")
    }
}
impl LazyItem for MeshFace {}

/// `FMeshMaterial`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MeshMaterial {
    pub poly_flags: u32,
    pub material: i32,
}
fields!(MeshMaterial {
    poly_flags,
    material
});

/// `FImpostorProps`: what a mesh is drawn as from far away.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ImpostorProps {
    pub material: ObjectRef,
    pub location: Vector,
    pub rotation: Rotator,
    pub scale: Vector,
    pub color: Color,
    pub space_mode: i32,
    pub draw_mode: i32,
    pub light_mode: i32,
}
fields!(ImpostorProps {
    material,
    location,
    rotation,
    scale,
    color,
    space_mode,
    draw_mode,
    light_mode
});

/// `ULodMesh`'s native data (with `UPrimitive`'s before it; `UMesh` stores
/// nothing). Only meshes from internal version 2 are read: older ones have
/// data whose layout isn't known.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LodMesh {
    pub primitive: Primitive,
    pub internal_version: i32,
    pub model_verts: i32,
    /// `FMeshVert`s, packed in a `DWORD` each.
    pub verts: Vec<u32>,
    pub materials: Vec<ObjectRef>,
    pub scale: Vector,
    pub origin: Vector,
    pub rot_origin: Rotator,
    pub face_level: Vec<u16>,
    pub faces: Vec<MeshFace>,
    pub collapse_wedge_thus: Vec<u16>,
    pub wedges: Vec<MeshWedge>,
    pub mesh_materials: Vec<MeshMaterial>,
    pub mesh_scale_max: f32,
    pub lod_hysteresis: f32,
    pub lod_strength: f32,
    pub lod_min_verts: i32,
    pub lod_morph: f32,
    pub lod_z_displace: f32,
    /// From internal version 3.
    pub impostor: Option<(Bool, ImpostorProps)>,
    /// From internal version 4.
    pub skin_tesselation_factor: Option<f32>,
}

/// The oldest internal version of a mesh that's read.
pub const LOD_MESH_MIN_VERSION: i32 = 2;

impl Serialize for LodMesh {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        self.primitive.serialize(ar)?;
        let at = ar.pos();
        ar.i32(&mut self.internal_version, "mesh")?;
        if self.internal_version < LOD_MESH_MIN_VERSION {
            return Err(Error::InvalidData {
                offset: at,
                reason: format!(
                    "meshes before internal version {} aren't read: it's {}",
                    LOD_MESH_MIN_VERSION, self.internal_version
                ),
            });
        }
        ar.i32(&mut self.model_verts, "mesh")?;
        self.verts.serialize(ar)?;
        self.materials.serialize(ar)?;
        self.scale.serialize(ar)?;
        self.origin.serialize(ar)?;
        self.rot_origin.serialize(ar)?;
        self.face_level.serialize(ar)?;
        self.faces.serialize(ar)?;
        self.collapse_wedge_thus.serialize(ar)?;
        self.wedges.serialize(ar)?;
        self.mesh_materials.serialize(ar)?;
        ar.f32(&mut self.mesh_scale_max, "mesh")?;
        ar.f32(&mut self.lod_hysteresis, "mesh")?;
        ar.f32(&mut self.lod_strength, "mesh")?;
        ar.i32(&mut self.lod_min_verts, "mesh")?;
        ar.f32(&mut self.lod_morph, "mesh")?;
        ar.f32(&mut self.lod_z_displace, "mesh")?;
        if self.internal_version >= 3 {
            let (present, props) = self.impostor.get_or_insert_default();
            ar.u32(present, "mesh")?;
            props.serialize(ar)?;
        }
        if self.internal_version >= 4 {
            ar.f32(self.skin_tesselation_factor.get_or_insert(0.0), "mesh")?;
        }
        Ok(())
    }
}

/// `VJointPos`: a bone's reference position. The engine writes `XSize`
/// twice and `YSize` never (`XSize, XSize, ZSize`), so the second of
/// `sizes` is the `XSize` it reads.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct JointPos {
    pub orientation: Quat,
    pub position: Vector,
    pub length: f32,
    pub sizes: [f32; 3],
}

impl Serialize for JointPos {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        self.orientation.serialize(ar)?;
        self.position.serialize(ar)?;
        ar.f32(&mut self.length, "joint")?;
        for size in &mut self.sizes {
            ar.f32(size, "joint")?;
        }
        Ok(())
    }
}

/// `FMeshBone`: a bone of a mesh's skeleton.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MeshBone {
    pub name: NameRef,
    pub flags: u32,
    pub position: JointPos,
    pub num_children: i32,
    /// The index of its parent; the root's is its own, 0.
    pub parent: i32,
}
fields!(MeshBone {
    name,
    flags,
    position,
    num_children,
    parent
});

/// `VWeightIndex`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WeightIndex {
    pub point_indices: Vec<u16>,
    pub weight_base: i32,
}
fields!(WeightIndex {
    point_indices,
    weight_base
});

/// `VBoneInfluence`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BoneInfluence {
    pub weight: u16,
    pub bone: u16,
}
fields!(BoneInfluence { weight, bone });

/// `FVertInfluence`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct VertInfluence {
    pub weight: f32,
    pub vertex: u16,
    pub bone: u16,
}
fields!(VertInfluence {
    weight,
    vertex,
    bone
});
impl LazyItem for VertInfluence {}

/// `VTriangle`: a raw face.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Triangle {
    pub wedges: [u16; 3],
    pub material: u8,
    pub aux_material: u8,
    pub smoothing_groups: u32,
}

impl Serialize for Triangle {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        for wedge in &mut self.wedges {
            ar.u16(wedge, "triangle")?;
        }
        ar.u8(&mut self.material, "triangle")?;
        ar.u8(&mut self.aux_material, "triangle")?;
        ar.u32(&mut self.smoothing_groups, "triangle")
    }
}
impl LazyItem for Triangle {}

/// `FSkinPoint`: a vertex and its packed normal.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SkinPoint {
    pub point: Vector,
    pub normal: u32,
}
fields!(SkinPoint { point, normal });

/// `FSkelMeshSection`, as stored: `TotalWedges` isn't.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SkelMeshSection {
    pub material: u16,
    pub first_index: u16,
    pub min_index: u16,
    pub max_index: u16,
    pub total_verts: u16,
    pub max_influences: u16,
    pub shader: u16,
    pub first_face: u16,
    pub total_faces: u16,
}
fields!(SkelMeshSection {
    material,
    first_index,
    min_index,
    max_index,
    total_verts,
    max_influences,
    shader,
    first_face,
    total_faces
});

/// `FRawIndexBuffer`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawIndexBuffer {
    pub indices: Vec<u16>,
    pub revision: i32,
}
fields!(RawIndexBuffer { indices, revision });

/// `FAnimMeshVertex`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AnimMeshVertex {
    pub position: Vector,
    pub normal: Vector,
    pub u: f32,
    pub v: f32,
}
fields!(AnimMeshVertex {
    position,
    normal,
    u,
    v
});

/// `FSkinVertexStream`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SkinVertexStream {
    pub revision: i32,
    pub partial: Bool,
    pub stream_callback: Bool,
    pub vertices: Vec<AnimMeshVertex>,
}
fields!(SkinVertexStream {
    revision,
    partial,
    stream_callback,
    vertices
});

/// `FStaticLODModel`: a level of detail of a skeletal mesh.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StaticLodModel {
    pub skinning_stream: Vec<u32>,
    pub smooth_verts: Vec<SkinPoint>,
    pub smooth_stream_wedges: i32,
    pub smooth_sections: Vec<SkelMeshSection>,
    pub rigid_sections: Vec<SkelMeshSection>,
    pub smooth_index_buffer: RawIndexBuffer,
    pub rigid_index_buffer: RawIndexBuffer,
    pub rigid_vertex_stream: SkinVertexStream,
    pub influences: LazyArray<VertInfluence>,
    pub wedges: LazyArray<MeshWedge>,
    pub faces: LazyArray<MeshFace>,
    pub points: LazyArray<Vector>,
    pub display_factor: f32,
    pub lod_hysteresis: f32,
    pub dup_vert_count: i32,
    pub max_influences: i32,
    pub unique_subset: Bool,
    pub use_smoothing: Bool,
}
fields!(StaticLodModel {
    skinning_stream,
    smooth_verts,
    smooth_stream_wedges,
    smooth_sections,
    rigid_sections,
    smooth_index_buffer,
    rigid_index_buffer,
    rigid_vertex_stream,
    influences,
    wedges,
    faces,
    points,
    display_factor,
    lod_hysteresis,
    dup_vert_count,
    max_influences,
    unique_subset,
    use_smoothing
});

/// A bone's collision shape: `FSkelBoneSphere` (whose `size` is its radius
/// in `x`) or `FSkelBoneBox` (whose `size` is its radii).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BoneShape<S> {
    pub bone: NameRef,
    pub offset: Vector,
    pub size: S,
    /// From version 124; the engine gives older ones true.
    pub block_karma: Option<Bool>,
    /// From version 125: whether it blocks traces with extent, and without;
    /// the engine gives older ones true.
    pub block_extent: Option<(Bool, Bool)>,
}

impl<S: Serialize> Serialize for BoneShape<S> {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        self.bone.serialize(ar)?;
        self.offset.serialize(ar)?;
        self.size.serialize(ar)?;
        if ar.version() >= BONE_BLOCK_KARMA_VERSION {
            ar.u32(self.block_karma.get_or_insert(0), "bone collision")?;
        }
        if ar.version() >= BONE_BLOCK_EXTENT_VERSION {
            let (non_zero, zero) = self.block_extent.get_or_insert((0, 0));
            ar.u32(non_zero, "bone collision")?;
            ar.u32(zero, "bone collision")?;
        }
        Ok(())
    }
}

/// A skeletal mesh's collision, from version 122.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeshCollision {
    pub k_physics_props: ObjectRef,
    pub spheres: Vec<BoneShape<f32>>,
    pub boxes: Vec<BoneShape<Vector>>,
    pub box_models: Vec<ObjectRef>,
    /// From version 127.
    pub static_mesh: Option<ObjectRef>,
}

/// `USkeletalMesh`'s native data, after its [`LodMesh`]'s.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SkeletalMesh {
    pub lod_mesh: LodMesh,
    pub points: Vec<Vector>,
    pub ref_skeleton: Vec<MeshBone>,
    pub default_anim: ObjectRef,
    pub skeletal_depth: i32,
    pub multi_blends: Vec<WeightIndex>,
    pub weights: Vec<BoneInfluence>,
    /// Attachment aliases, each on the bone of the same index in
    /// `tag_names`.
    pub tag_aliases: Vec<NameRef>,
    pub tag_names: Vec<NameRef>,
    pub tag_coords: Vec<Coords>,
    pub lod_models: Vec<StaticLodModel>,
    pub default_ref_mesh: ObjectRef,
    pub raw_verts: LazyArray<Vector>,
    pub raw_wedges: LazyArray<MeshWedge>,
    pub raw_faces: LazyArray<Triangle>,
    pub raw_influences: LazyArray<VertInfluence>,
    pub raw_collapse_wedges: LazyArray<u16>,
    pub raw_face_level: LazyArray<u16>,
    /// From version 120.
    pub authentication_key: Option<u32>,
    /// From version 122.
    pub collision: Option<MeshCollision>,
}

impl Serialize for SkeletalMesh {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        self.lod_mesh.serialize(ar)?;
        self.points.serialize(ar)?;
        self.ref_skeleton.serialize(ar)?;
        self.default_anim.serialize(ar)?;
        ar.i32(&mut self.skeletal_depth, "skeletal mesh")?;
        self.multi_blends.serialize(ar)?;
        self.weights.serialize(ar)?;
        self.tag_aliases.serialize(ar)?;
        self.tag_names.serialize(ar)?;
        self.tag_coords.serialize(ar)?;
        // The internal version is at least 2 (see `LodMesh`).
        self.lod_models.serialize(ar)?;
        self.default_ref_mesh.serialize(ar)?;
        self.raw_verts.serialize(ar)?;
        self.raw_wedges.serialize(ar)?;
        self.raw_faces.serialize(ar)?;
        self.raw_influences.serialize(ar)?;
        self.raw_collapse_wedges.serialize(ar)?;
        self.raw_face_level.serialize(ar)?;
        if ar.version() >= MESH_AUTHENTICATION_VERSION {
            ar.u32(self.authentication_key.get_or_insert(0), "skeletal mesh")?;
        }
        if ar.version() >= MESH_COLLISION_VERSION {
            let collision = self.collision.get_or_insert_default();
            collision.k_physics_props.serialize(ar)?;
            collision.spheres.serialize(ar)?;
            collision.boxes.serialize(ar)?;
            collision.box_models.serialize(ar)?;
            if ar.version() >= MESH_COLLISION_STATIC_MESH_VERSION {
                collision
                    .static_mesh
                    .get_or_insert(ObjectRef::Null)
                    .serialize(ar)?;
            }
        }
        Ok(())
    }
}

/// `FNamedBone`: a bone an animation moves.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NamedBone {
    pub name: NameRef,
    pub flags: u32,
    pub parent: i32,
}
fields!(NamedBone {
    name,
    flags,
    parent
});

/// `AnalogTrack`: a bone's compressed keys.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AnalogTrack {
    pub flags: u32,
    pub key_quat: Vec<Quat>,
    pub key_pos: Vec<Vector>,
    pub key_time: Vec<f32>,
}
fields!(AnalogTrack {
    flags,
    key_quat,
    key_pos,
    key_time
});

/// `MotionChunk`: the keys of one sequence, for each bone.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MotionChunk {
    pub root_speed: Vector,
    pub track_time: f32,
    pub start_bone: i32,
    pub flags: u32,
    pub bone_indices: Vec<i32>,
    pub anim_tracks: Vec<AnalogTrack>,
    pub root_track: AnalogTrack,
}
fields!(MotionChunk {
    root_speed,
    track_time,
    start_bone,
    flags,
    bone_indices,
    anim_tracks,
    root_track
});

/// `FMeshAnimNotify`: something that happens at a time in a sequence.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AnimNotify {
    /// When, from 0 (the start) to 1 (the end).
    pub time: f32,
    /// The actor function to call, in old notifies.
    pub function: NameRef,
    /// From version 112.
    pub object: Option<ObjectRef>,
}

impl Serialize for AnimNotify {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        ar.f32(&mut self.time, "notify")?;
        self.function.serialize(ar)?;
        if ar.version() >= ANIM_NOTIFY_OBJECT_VERSION {
            self.object.get_or_insert(ObjectRef::Null).serialize(ar)?;
        }
        Ok(())
    }
}

/// `FMeshAnimSeq`: an animation sequence.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AnimSeq {
    /// From version 115, and first: where the animation browser was.
    pub bookmark: Option<f32>,
    pub name: NameRef,
    pub groups: Vec<NameRef>,
    pub start_frame: i32,
    pub num_frames: i32,
    pub notifies: Vec<AnimNotify>,
    /// Frames a second.
    pub rate: f32,
}

impl Serialize for AnimSeq {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        if ar.version() >= ANIM_BOOKMARK_VERSION {
            ar.f32(self.bookmark.get_or_insert(0.0), "animation sequence")?;
        }
        self.name.serialize(ar)?;
        self.groups.serialize(ar)?;
        ar.i32(&mut self.start_frame, "animation sequence")?;
        ar.i32(&mut self.num_frames, "animation sequence")?;
        self.notifies.serialize(ar)?;
        ar.f32(&mut self.rate, "animation sequence")
    }
}

/// `UMeshAnimation`'s native data.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeshAnimation {
    pub internal_version: i32,
    pub ref_bones: Vec<NamedBone>,
    /// Each sequence's keys, by the sequence's index.
    pub moves: Vec<MotionChunk>,
    pub sequences: Vec<AnimSeq>,
}
fields!(MeshAnimation {
    internal_version,
    ref_bones,
    moves,
    sequences
});
