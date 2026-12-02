//! Static meshes, their placed instances' lighting, convex volumes and
//! vertex-animated meshes: the native data of `UStaticMesh`,
//! `UStaticMeshInstance` (`Engine/Src/UnStaticMesh.cpp`,
//! `Engine/Inc/UnStaticMesh.h`, `UnkDOP.h`), `UConvexVolume`
//! (`UnConvexVolume.cpp`) and `UVertMesh` (`UnVertMesh.cpp`).

use crate::archive::{Archive, LazyArray, LazyItem, Serialize};
use crate::bsp::Plane;
use crate::geometry::{BoundingBox, Sphere, Vector};
use crate::media::Color;
use crate::mesh::{AnimMeshVertex, AnimSeq, Bool, LodMesh, MeshUv, Primitive, RawIndexBuffer};
use crate::{Error, ObjectRef, Result};

/// The oldest version whose static meshes are read: before it, their
/// collision is in an older form.
pub const STATIC_MESH_MIN_VERSION: u16 = 126;
/// The oldest version whose static mesh instances are read: before it,
/// their colours are in an older form.
pub const STATIC_MESH_INSTANCE_MIN_VERSION: u16 = 112;
/// The most UV channels a raw triangle has (`UVs[3][8]`).
pub const STATIC_MESH_MAX_UVS: usize = 8;
/// The licensee version whose static meshes have a smoothing threshold;
/// those after it have smoothing angles.
pub const SMOOTHING_THRESHOLD_LICENSEE: u16 = 0x16;

/// Refuses data before `min`, which isn't read.
fn from_version(ar: &dyn Archive, min: u16, what: &str) -> Result<()> {
    if ar.version() < min {
        return Err(Error::InvalidData {
            offset: ar.pos(),
            reason: format!(
                "{} before version {} aren't read: it's {}",
                what,
                min,
                ar.version()
            ),
        });
    }
    Ok(())
}

/// `FStaticMeshSection`: a range of the index buffer drawn with one
/// material (the mesh's `Materials` property, by index).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StaticMeshSection {
    pub is_strip: Bool,
    pub first_index: u16,
    pub min_vertex_index: u16,
    pub max_vertex_index: u16,
    pub num_triangles: u16,
    pub num_primitives: u16,
}
fields!(StaticMeshSection {
    is_strip,
    first_index,
    min_vertex_index,
    max_vertex_index,
    num_triangles,
    num_primitives
});

/// `FStaticMeshVertex`, as stored from version 112.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct StaticMeshVertex {
    pub position: Vector,
    pub normal: Vector,
}
fields!(StaticMeshVertex { position, normal });

/// `FStaticMeshVertexStream`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StaticMeshVertexStream {
    pub vertices: Vec<StaticMeshVertex>,
    pub revision: i32,
}
fields!(StaticMeshVertexStream { vertices, revision });

/// `FRawColorStream`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ColorStream {
    pub colors: Vec<Color>,
    pub revision: i32,
}
fields!(ColorStream { colors, revision });

/// `FStaticMeshUVStream`: a UV channel.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UvStream {
    pub uvs: Vec<MeshUv>,
    pub coordinate_index: i32,
    pub revision: i32,
}
fields!(UvStream {
    uvs,
    coordinate_index,
    revision
});

/// `FkDOPNode`: a node of a static mesh's collision tree. A leaf's two
/// values are the range of triangles in it (count, start); another's, its
/// children.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct KDopNode {
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub is_leaf: Bool,
    pub values: [u16; 2],
}

impl Serialize for KDopNode {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        for value in self.min.iter_mut().chain(&mut self.max) {
            ar.f32(value, "kDOP node")?;
        }
        ar.u32(&mut self.is_leaf, "kDOP node")?;
        for value in &mut self.values {
            ar.u16(value, "kDOP node")?;
        }
        Ok(())
    }
}

/// `FkDOPCollisionTriangle`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KDopTriangle {
    pub vertices: [u16; 3],
    pub material: u16,
}

impl Serialize for KDopTriangle {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        for vertex in &mut self.vertices {
            ar.u16(vertex, "kDOP triangle")?;
        }
        ar.u16(&mut self.material, "kDOP triangle")
    }
}

/// `FkDOPTree`: a static mesh's collision.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct KDopTree {
    pub nodes: Vec<KDopNode>,
    pub triangles: Vec<KDopTriangle>,
}
fields!(KDopTree { nodes, triangles });

/// `FStaticMeshTriangle`, as stored from version 112: a triangle as it was
/// imported.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StaticMeshTriangle {
    pub vertices: [Vector; 3],
    /// `NumUVs`, as stored: at most 8; the engine reads none if it's
    /// negative.
    pub num_uvs: i32,
    /// For each UV channel, each vertex's coordinates.
    pub uvs: Vec<[MeshUv; 3]>,
    pub colors: [Color; 3],
    pub material: i32,
    pub smoothing_mask: u32,
}

impl Serialize for StaticMeshTriangle {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        for vertex in &mut self.vertices {
            vertex.serialize(ar)?;
        }
        let at = ar.pos();
        ar.i32(&mut self.num_uvs, "static mesh triangle")?;
        // `UVs` is an array of 8 a vertex: the engine would write past it.
        let count = usize::try_from(self.num_uvs).unwrap_or(0);
        if count > STATIC_MESH_MAX_UVS {
            return Err(Error::InvalidData {
                offset: at,
                reason: format!(
                    "a triangle has {} UV channels, more than {}",
                    count, STATIC_MESH_MAX_UVS
                ),
            });
        }
        if ar.is_loading() {
            self.uvs = vec![[MeshUv::default(); 3]; count];
        }
        for channel in &mut self.uvs {
            for uv in channel {
                uv.serialize(ar)?;
            }
        }
        for color in &mut self.colors {
            color.serialize(ar)?;
        }
        ar.i32(&mut self.material, "static mesh triangle")?;
        ar.u32(&mut self.smoothing_mask, "static mesh triangle")
    }
}
impl LazyItem for StaticMeshTriangle {}

/// `UStaticMesh`'s native data (with `UPrimitive`'s before it), from
/// version 126.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StaticMesh {
    pub primitive: Primitive,
    pub sections: Vec<StaticMeshSection>,
    pub bounding_box: BoundingBox,
    pub vertex_stream: StaticMeshVertexStream,
    pub color_stream: ColorStream,
    pub alpha_stream: ColorStream,
    pub uv_streams: Vec<UvStream>,
    pub index_buffer: RawIndexBuffer,
    pub wireframe_index_buffer: RawIndexBuffer,
    pub collision_model: ObjectRef,
    pub kdop_tree: KDopTree,
    pub raw_triangles: LazyArray<StaticMeshTriangle>,
    pub internal_version: i32,
    /// Licensee version 0x16's smoothing threshold.
    pub smoothing_threshold: Option<f32>,
    /// Later licensees' smoothing angles.
    pub max_smoothing_angles: Option<Vec<f32>>,
    pub k_physics_props: ObjectRef,
    pub authentication_key: u32,
}

impl Serialize for StaticMesh {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        from_version(ar, STATIC_MESH_MIN_VERSION, "static meshes")?;
        self.primitive.serialize(ar)?;
        self.sections.serialize(ar)?;
        self.bounding_box.serialize(ar)?;
        self.vertex_stream.serialize(ar)?;
        self.color_stream.serialize(ar)?;
        self.alpha_stream.serialize(ar)?;
        self.uv_streams.serialize(ar)?;
        self.index_buffer.serialize(ar)?;
        self.wireframe_index_buffer.serialize(ar)?;
        self.collision_model.serialize(ar)?;
        self.kdop_tree.serialize(ar)?;
        self.raw_triangles.serialize(ar)?;
        ar.i32(&mut self.internal_version, "static mesh")?;
        let licensee = ar.licensee_version();
        if licensee == SMOOTHING_THRESHOLD_LICENSEE {
            ar.f32(self.smoothing_threshold.get_or_insert(0.0), "static mesh")?;
        } else if licensee > SMOOTHING_THRESHOLD_LICENSEE {
            self.max_smoothing_angles
                .get_or_insert_default()
                .serialize(ar)?;
        }
        self.k_physics_props.serialize(ar)?;
        ar.u32(&mut self.authentication_key, "static mesh")
    }
}

/// `FStaticMeshLightInfo`: a light on a placed static mesh, and which of
/// its vertices it reaches.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StaticMeshLightInfo {
    pub light: ObjectRef,
    pub visibility_bits: Vec<u8>,
    pub applied: Bool,
}
fields!(StaticMeshLightInfo {
    light,
    visibility_bits,
    applied
});

/// `UStaticMeshInstance`'s native data, from version 112: a placed static
/// mesh's baked vertex colours and the lights on it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StaticMeshInstance {
    pub color_stream: ColorStream,
    pub lights: Vec<StaticMeshLightInfo>,
}

impl Serialize for StaticMeshInstance {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        from_version(
            ar,
            STATIC_MESH_INSTANCE_MIN_VERSION,
            "static mesh instances",
        )?;
        self.color_stream.serialize(ar)?;
        self.lights.serialize(ar)
    }
}

/// `FConvexVolumeFace`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConvexVolumeFace {
    pub plane: Plane,
    pub vertices: Vec<Vector>,
}
fields!(ConvexVolumeFace { plane, vertices });

/// `FConvexVolumeEdge`: the two faces that share it, and the first of its
/// vertices in each.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ConvexVolumeEdge {
    pub faces: [i32; 2],
    pub vertices: [i32; 2],
}

impl Serialize for ConvexVolumeEdge {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        for value in self.faces.iter_mut().chain(&mut self.vertices) {
            ar.i32(value, "convex volume edge")?;
        }
        Ok(())
    }
}

/// `UConvexVolume`'s native data (with `UPrimitive`'s before it).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConvexVolume {
    pub primitive: Primitive,
    pub faces: Vec<ConvexVolumeFace>,
    pub edges: Vec<ConvexVolumeEdge>,
    pub bounding_box: BoundingBox,
}
fields!(ConvexVolume {
    primitive,
    faces,
    edges,
    bounding_box
});

/// `FAnimMeshVertexStream`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AnimMeshVertexStream {
    pub vertices: Vec<AnimMeshVertex>,
    pub revision: i32,
}
fields!(AnimMeshVertexStream { vertices, revision });

/// `UVertMesh`'s native data, after its [`LodMesh`]'s: a vertex-animated
/// mesh.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VertMesh {
    pub lod_mesh: LodMesh,
    pub vertex_stream: AnimMeshVertexStream,
    /// Every frame's vertices, packed (`FMeshVert`).
    pub anim_verts: Vec<u32>,
    pub frame_keys: Vec<f32>,
    pub sequences: Vec<AnimSeq>,
    /// Every frame's normals, packed (`FMeshNorm`).
    pub anim_normals: Vec<u32>,
    /// Vertices a frame.
    pub frame_verts: i32,
    pub anim_frames: i32,
    pub bounding_boxes: Vec<BoundingBox>,
    pub bounding_spheres: Vec<Sphere>,
}
fields!(VertMesh {
    lod_mesh,
    vertex_stream,
    anim_verts,
    frame_keys,
    sequences,
    anim_normals,
    frame_verts,
    anim_frames,
    bounding_boxes,
    bounding_spheres
});
