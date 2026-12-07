//! Brushes' polygons: `UPolys` and `FPoly` (`Engine/Inc/UnObj.h`,
//! `operator<<( FArchive&, FPoly& )` in `Engine/Src/UnModel.cpp`).

use crate::archive::{Archive, NameRef, Serialize};
use crate::{Error, ObjectRef, Result};

/// The most vertices a polygon has (`FPoly::MAX_VERTICES`): its vertices
/// are a fixed array of this many.
pub const POLY_MAX_VERTICES: usize = 16;

/// The version from which a polygon has no texture panning
/// (`PanU`, `PanV`): before it, they come after its brush polygon.
pub const POLY_PAN_VERSION: u16 = 78;

/// The version from which a polygon has a light map scale.
pub const POLY_LIGHT_MAP_SCALE_VERSION: u16 = 106;

/// `FVector`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Vector {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Serialize for Vector {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        ar.f32(&mut self.x, "vector")?;
        ar.f32(&mut self.y, "vector")?;
        ar.f32(&mut self.z, "vector")
    }
}

impl Vector {
    fn dot(self, other: Vector) -> f32 {
        self.x * other.x + self.y * other.y + self.z * other.z
    }

    fn scaled(self, by: f32) -> Vector {
        Vector {
            x: self.x * by,
            y: self.y * by,
            z: self.z * by,
        }
    }

    fn minus(self, other: Vector) -> Vector {
        Vector {
            x: self.x - other.x,
            y: self.y - other.y,
            z: self.z - other.z,
        }
    }
}

/// `FPoly`: a polygon of a brush, as it's stored.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Poly {
    /// `NumVertices`, as stored. The engine reads that many vertices: none
    /// if it's negative.
    pub num_vertices: i32,
    /// Its base point: where its texture's origin is.
    pub base: Vector,
    pub normal: Vector,
    pub texture_u: Vector,
    pub texture_v: Vector,
    pub vertices: Vec<Vector>,
    /// `PF_` flags.
    pub flags: u32,
    /// The brush it came from (`ABrush`), or `None`.
    pub actor: ObjectRef,
    pub material: ObjectRef,
    pub item_name: NameRef,
    /// `iLink`: the BSP surface, or the first identical polygon of its brush.
    pub link: i32,
    /// `iBrushPoly`: the polygon of the editor's brush it came from.
    pub brush_poly: i32,
    /// Before version 78: its texture's panning (`PanU`, `PanV`), which the
    /// engine moves `base` by when it loads it (see [`Poly::loaded_base`]).
    pub pan: Option<(u16, u16)>,
    /// From version 106: the size of a light map texel in units. The engine
    /// gives older ones 32.
    pub light_map_scale: Option<f32>,
}

impl Serialize for Poly {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        let at = ar.pos();
        ar.index(&mut self.num_vertices, "polygon")?;
        // `Vertex` is an array of 16: the engine would write past it.
        let count = usize::try_from(self.num_vertices).unwrap_or(0);
        if count > POLY_MAX_VERTICES {
            return Err(Error::InvalidData {
                offset: at,
                reason: format!(
                    "a polygon has {} vertices, more than {}",
                    count, POLY_MAX_VERTICES
                ),
            });
        }
        self.base.serialize(ar)?;
        self.normal.serialize(ar)?;
        self.texture_u.serialize(ar)?;
        self.texture_v.serialize(ar)?;
        if ar.is_loading() {
            self.vertices = vec![Vector::default(); count];
        }
        for vertex in &mut self.vertices {
            vertex.serialize(ar)?;
        }
        ar.u32(&mut self.flags, "polygon")?;
        ar.object(&mut self.actor, "polygon")?;
        ar.object(&mut self.material, "polygon")?;
        ar.name(&mut self.item_name, "polygon")?;
        ar.index(&mut self.link, "polygon")?;
        ar.index(&mut self.brush_poly, "polygon")?;
        if ar.version() < POLY_PAN_VERSION {
            let (u, v) = self.pan.get_or_insert((0, 0));
            ar.u16(u, "polygon")?;
            ar.u16(v, "polygon")?;
        }
        if ar.version() >= POLY_LIGHT_MAP_SCALE_VERSION {
            ar.f32(self.light_map_scale.get_or_insert(0.0), "polygon")?;
        }
        Ok(())
    }
}

impl Poly {
    /// Its base point as the engine has it once it's loaded: before version
    /// 78, moved back along its texture's axes by its panning
    /// (`Base -= TextureU / |TextureU|² * PanU`, and likewise for V).
    pub fn loaded_base(&self) -> Vector {
        let Some((u, v)) = self.pan else {
            return self.base;
        };
        // The panning is signed (`SWORD`).
        let (u, v) = (f32::from(u as i16), f32::from(v as i16));
        let along = |axis: Vector, pan: f32| axis.scaled(pan / axis.dot(axis));
        self.base
            .minus(along(self.texture_u, u))
            .minus(along(self.texture_v, v))
    }
}

/// `UPolys`'s native data: a brush's polygons.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Polys {
    /// `DbMax`, as stored: the engine writes the number of polygons and
    /// ignores it when it reads.
    pub max: i32,
    pub polys: Vec<Poly>,
}

impl Serialize for Polys {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        let at = ar.pos();
        let mut count = i32::try_from(self.polys.len()).expect("fewer than 2^31 polygons");
        // Plain integers, not compact indices.
        ar.i32(&mut count, "polygons")?;
        ar.i32(&mut self.max, "polygons")?;
        if !ar.is_loading() {
            for poly in &mut self.polys {
                poly.serialize(ar)?;
            }
            return Ok(());
        }
        // `TArray::AddZeroed` fails on a negative count.
        let count = usize::try_from(count).map_err(|_| Error::InvalidData {
            offset: at,
            reason: format!("{} polygons", count),
        })?;
        // One at a time, so that a count too big for the data fails when
        // the data runs out, rather than allocating for it first.
        self.polys = Vec::new();
        for _ in 0..count {
            let mut poly = Poly::default();
            poly.serialize(ar)?;
            self.polys.push(poly);
        }
        Ok(())
    }
}

/// `FQuat`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Quat {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

impl Serialize for Quat {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        ar.f32(&mut self.x, "quaternion")?;
        ar.f32(&mut self.y, "quaternion")?;
        ar.f32(&mut self.z, "quaternion")?;
        ar.f32(&mut self.w, "quaternion")
    }
}

/// `FRotator`, in units of 65536 to a turn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rotator {
    pub pitch: i32,
    pub yaw: i32,
    pub roll: i32,
}

impl Serialize for Rotator {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        ar.i32(&mut self.pitch, "rotator")?;
        ar.i32(&mut self.yaw, "rotator")?;
        ar.i32(&mut self.roll, "rotator")
    }
}

/// `FCoords`: an origin and three axes.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Coords {
    pub origin: Vector,
    pub x_axis: Vector,
    pub y_axis: Vector,
    pub z_axis: Vector,
}

impl Serialize for Coords {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        self.origin.serialize(ar)?;
        self.x_axis.serialize(ar)?;
        self.y_axis.serialize(ar)?;
        self.z_axis.serialize(ar)
    }
}

/// `FBox`: its corners, and whether it's been set.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BoundingBox {
    pub min: Vector,
    pub max: Vector,
    pub is_valid: u8,
}

impl Serialize for BoundingBox {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        self.min.serialize(ar)?;
        self.max.serialize(ar)?;
        ar.u8(&mut self.is_valid, "bounding box")
    }
}

/// The version up to which a sphere (`FSphere`) has no radius: it's stored
/// as a vector, and from the next as a plane.
pub const SPHERE_RADIUS_VERSION: u16 = 62;

/// `FSphere`: its centre and, from version 62, its radius.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Sphere {
    pub center: Vector,
    pub radius: Option<f32>,
}

impl Serialize for Sphere {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        self.center.serialize(ar)?;
        if ar.version() >= SPHERE_RADIUS_VERSION {
            ar.f32(self.radius.get_or_insert(0.0), "sphere")?;
        }
        Ok(())
    }
}

impl crate::archive::LazyItem for Vector {}

/// `FMatrix`: 16 floats, by rows. A transform's translation is its last
/// row.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Matrix(pub [f32; 16]);

impl Serialize for Matrix {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        for value in &mut self.0 {
            ar.f32(value, "matrix")?;
        }
        Ok(())
    }
}

impl Matrix {
    /// Where a transform puts its origin: its last row.
    pub fn origin(&self) -> Vector {
        Vector {
            x: self.0[12],
            y: self.0[13],
            z: self.0[14],
        }
    }
}
