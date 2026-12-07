//! A brush's or a level's BSP: `UModel`'s native data, after `UPrimitive`'s
//! (`UModel::Serialize` in `Engine/Src/UnModel.cpp`; the types in
//! `Engine/Inc/UnObj.h` and `UnModel.h`).

use crate::archive::{Archive, LazyArray, Serialize};
use crate::geometry::{BoundingBox, Sphere, Vector};
use crate::mesh::{Bool, Primitive};
use crate::{Error, ObjectRef, Result};

/// The oldest version whose models are read: before it, their light maps
/// and render data are in older forms.
pub const MODEL_MIN_VERSION: u16 = 110;
/// Before this version, a node has an inclusive bounding sphere too.
pub const NODE_INCLUSIVE_SPHERE_VERSION: u16 = 123;
/// From this version, a light map texture has its static texture.
pub const LIGHT_MAP_STATIC_TEXTURE_VERSION: u16 = 116;
/// The most zones a model has (`FBspNode::MAX_ZONES`): its zones are a
/// fixed array of this many.
pub const MAX_ZONES: usize = 64;

/// A compact index, as a field.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Index(pub i32);

impl Serialize for Index {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        ar.index(&mut self.0, "index")
    }
}

/// `FPlane`: a normal and a distance.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Plane {
    pub normal: Vector,
    pub w: f32,
}
fields!(Plane { normal, w });

/// `FBspNode`, as stored from version 110.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BspNode {
    pub plane: Plane,
    pub zone_mask: u64,
    pub flags: u8,
    pub vert_pool: Index,
    pub surf: Index,
    /// Back, front and coplanar.
    pub children: [Index; 3],
    pub collision_bound: Index,
    pub render_bound: Index,
    pub exclusive_sphere: Sphere,
    /// Before version 123.
    pub inclusive_sphere: Option<Sphere>,
    pub zones: [u8; 2],
    pub num_vertices: u8,
    pub leaves: [i32; 2],
    pub section: i32,
    pub first_vertex: i32,
    pub light_map: i32,
}

impl Serialize for BspNode {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        self.plane.serialize(ar)?;
        self.zone_mask.serialize(ar)?;
        ar.u8(&mut self.flags, "node")?;
        self.vert_pool.serialize(ar)?;
        self.surf.serialize(ar)?;
        for child in &mut self.children {
            child.serialize(ar)?;
        }
        self.collision_bound.serialize(ar)?;
        self.render_bound.serialize(ar)?;
        self.exclusive_sphere.serialize(ar)?;
        if ar.version() < NODE_INCLUSIVE_SPHERE_VERSION {
            self.inclusive_sphere
                .get_or_insert_default()
                .serialize(ar)?;
        }
        for zone in &mut self.zones {
            ar.u8(zone, "node")?;
        }
        ar.u8(&mut self.num_vertices, "node")?;
        for leaf in &mut self.leaves {
            ar.i32(leaf, "node")?;
        }
        ar.i32(&mut self.section, "node")?;
        ar.i32(&mut self.first_vertex, "node")?;
        ar.i32(&mut self.light_map, "node")
    }
}

/// `FBspSurf`: a surface of the BSP, as stored from version 110.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BspSurf {
    pub material: ObjectRef,
    /// `PF_` flags.
    pub poly_flags: u32,
    pub base: Index,
    pub normal: Index,
    pub texture_u: Index,
    pub texture_v: Index,
    pub brush_poly: Index,
    /// The brush it came from.
    pub actor: ObjectRef,
    pub plane: Plane,
    pub light_map_scale: f32,
}
fields!(BspSurf {
    material,
    poly_flags,
    base,
    normal,
    texture_u,
    texture_v,
    brush_poly,
    actor,
    plane,
    light_map_scale
});

/// `FVert`: a vertex of a node, and the side it shares.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Vert {
    pub vertex: Index,
    pub side: Index,
}
fields!(Vert { vertex, side });

/// `FZoneProperties`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ZoneProperties {
    /// Its `ZoneInfo`, or `None` for the level's own.
    pub actor: ObjectRef,
    /// Bit `j` of zone `i`'s: whether it's next to zone `j`.
    pub connectivity: u64,
    /// Bit `j` of zone `i`'s: whether it can see zone `j`.
    pub visibility: u64,
    pub last_render_time: f32,
}
fields!(ZoneProperties {
    actor,
    connectivity,
    visibility,
    last_render_time
});

/// `FLeaf`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Leaf {
    pub zone: Index,
    pub permeating: Index,
    pub volumetric: Index,
    pub visible_zones: u64,
}
fields!(Leaf {
    zone,
    permeating,
    volumetric,
    visible_zones
});

/// `FBspVertex`, as stored from version 109: its normal comes last.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BspVertex {
    pub position: Vector,
    pub u: f32,
    pub v: f32,
    pub u2: f32,
    pub v2: f32,
    pub normal: Vector,
}
fields!(BspVertex {
    position,
    u,
    v,
    u2,
    v2,
    normal
});

/// `FBspSection`: the nodes drawn together, with one material.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BspSection {
    /// `FBspVertexStream`: its vertices and revision.
    pub vertices: Vec<BspVertex>,
    pub revision: i32,
    pub material: ObjectRef,
    pub num_nodes: i32,
    pub poly_flags: u32,
    pub light_map_texture: i32,
}
fields!(BspSection {
    vertices,
    revision,
    material,
    num_nodes,
    poly_flags,
    light_map_texture
});

/// `FLightBitmap`: a light's visibility on a light map, as stored from
/// version 107.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LightBitmap {
    pub light: ObjectRef,
    pub bits: Vec<u8>,
    pub size_x: i32,
    pub size_y: i32,
    pub stride: i32,
    pub min_x: i32,
    pub min_y: i32,
    pub max_x: i32,
    pub max_y: i32,
}
fields!(LightBitmap {
    light,
    bits,
    size_x,
    size_y,
    stride,
    min_x,
    min_y,
    max_x,
    max_y
});

/// `FLightMap`, as stored from version 110.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LightMap {
    pub texture: Index,
    pub surf: Index,
    pub zone: Index,
    pub offset_x: Index,
    pub offset_y: Index,
    pub size_x: Index,
    pub size_y: Index,
    /// `FMatrix`, by rows.
    pub world_to_light_map: [f32; 16],
    pub base: Vector,
    pub x: Vector,
    pub y: Vector,
    pub bitmaps: Vec<LightBitmap>,
    pub level: ObjectRef,
    pub revision: i32,
}

impl Serialize for LightMap {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        self.texture.serialize(ar)?;
        self.surf.serialize(ar)?;
        self.zone.serialize(ar)?;
        self.offset_x.serialize(ar)?;
        self.offset_y.serialize(ar)?;
        self.size_x.serialize(ar)?;
        self.size_y.serialize(ar)?;
        for value in &mut self.world_to_light_map {
            ar.f32(value, "light map")?;
        }
        self.base.serialize(ar)?;
        self.x.serialize(ar)?;
        self.y.serialize(ar)?;
        self.bitmaps.serialize(ar)?;
        self.level.serialize(ar)?;
        ar.i32(&mut self.revision, "light map")
    }
}

/// `FStaticLightMapTexture`: a light map texture's two mipmaps.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StaticLightMapTexture {
    pub data: [LazyArray<u8>; 2],
    pub format: u8,
    pub width: i32,
    pub height: i32,
    pub revision: i32,
}

impl Serialize for StaticLightMapTexture {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        for data in &mut self.data {
            data.serialize(ar)?;
        }
        ar.u8(&mut self.format, "light map texture")?;
        ar.i32(&mut self.width, "light map texture")?;
        ar.i32(&mut self.height, "light map texture")?;
        ar.i32(&mut self.revision, "light map texture")
    }
}

/// `FLightMapTexture`: light maps packed into a texture.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LightMapTexture {
    pub level: ObjectRef,
    /// The light maps in it, by index.
    pub light_maps: Vec<i32>,
    pub cache_id: u64,
    pub revision: i32,
    /// From version 116.
    pub static_texture: Option<StaticLightMapTexture>,
}

impl Serialize for LightMapTexture {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        self.level.serialize(ar)?;
        self.light_maps.serialize(ar)?;
        self.cache_id.serialize(ar)?;
        ar.i32(&mut self.revision, "light map texture")?;
        if ar.version() >= LIGHT_MAP_STATIC_TEXTURE_VERSION {
            self.static_texture.get_or_insert_default().serialize(ar)?;
        }
        Ok(())
    }
}

/// `UModel`'s native data (with `UPrimitive`'s before it), from version
/// 110.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Model {
    pub primitive: Primitive,
    pub vectors: Vec<Vector>,
    pub points: Vec<Vector>,
    pub nodes: Vec<BspNode>,
    pub surfs: Vec<BspSurf>,
    pub verts: Vec<Vert>,
    pub num_shared_sides: i32,
    /// `NumZones` of them, at most 64.
    pub zones: Vec<ZoneProperties>,
    /// The brush's polygons (`Polys`), or `None`.
    pub polys: ObjectRef,
    pub bounds: Vec<BoundingBox>,
    pub leaf_hulls: Vec<i32>,
    pub leaves: Vec<Leaf>,
    /// The lights that light it.
    pub lights: Vec<ObjectRef>,
    pub root_outside: Bool,
    pub linked: Bool,
    pub sections: Vec<BspSection>,
    pub light_maps: Vec<LightMap>,
    pub light_map_textures: Vec<LightMapTexture>,
}

impl Serialize for Model {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        if ar.version() < MODEL_MIN_VERSION {
            return Err(Error::InvalidData {
                offset: ar.pos(),
                reason: format!(
                    "models before version {} aren't read: it's {}",
                    MODEL_MIN_VERSION,
                    ar.version()
                ),
            });
        }
        self.primitive.serialize(ar)?;
        self.vectors.serialize(ar)?;
        self.points.serialize(ar)?;
        self.nodes.serialize(ar)?;
        self.surfs.serialize(ar)?;
        self.verts.serialize(ar)?;
        ar.i32(&mut self.num_shared_sides, "model")?;
        let at = ar.pos();
        let mut num_zones = i32::try_from(self.zones.len()).expect("at most 64 zones");
        ar.i32(&mut num_zones, "model")?;
        // `Zones` is an array of 64: the engine would write past it.
        let count = usize::try_from(num_zones)
            .ok()
            .filter(|&n| n <= MAX_ZONES)
            .ok_or_else(|| Error::InvalidData {
                offset: at,
                reason: format!("a model has {} zones, not 0 to {}", num_zones, MAX_ZONES),
            })?;
        if ar.is_loading() {
            self.zones = vec![ZoneProperties::default(); count];
        }
        for zone in &mut self.zones {
            zone.serialize(ar)?;
        }
        self.polys.serialize(ar)?;
        self.bounds.serialize(ar)?;
        self.leaf_hulls.serialize(ar)?;
        self.leaves.serialize(ar)?;
        self.lights.serialize(ar)?;
        ar.u32(&mut self.root_outside, "model")?;
        ar.u32(&mut self.linked, "model")?;
        self.sections.serialize(ar)?;
        self.light_maps.serialize(ar)?;
        self.light_map_textures.serialize(ar)
    }
}
