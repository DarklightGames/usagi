//! Terrain: `UTerrainSector`'s native data, a patch of a terrain's quads
//! (`Engine/Src/UnTerrain.cpp`, `Engine/Inc/UnTerrain.h`).

use crate::archive::{Archive, Serialize};
use crate::geometry::{BoundingBox, Sphere, Vector};
use crate::static_mesh::ColorStream;
use crate::{ObjectRef, Result};

/// Before this version, a sector was a primitive, and starts with its
/// bounds.
pub const TERRAIN_SECTOR_PRIMITIVE_VERSION: u16 = 94;
/// Before this version, a sector's bounds are its 8 corners, and a colour
/// stream follows its lights.
pub const TERRAIN_SECTOR_BOX_VERSION: u16 = 117;
/// Before this version, a vertex stream follows a sector's lights.
pub const TERRAIN_SECTOR_STREAM_VERSION: u16 = 89;

/// `FTerrainSectorLightInfo`: a light on a sector, and which of its
/// vertices it reaches.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TerrainSectorLightInfo {
    pub light: ObjectRef,
    pub visibility_bitmap: Vec<u8>,
}
fields!(TerrainSectorLightInfo {
    light,
    visibility_bitmap
});

/// A sector's bounds, as stored.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TerrainSectorBounds {
    /// From version 117.
    Box(BoundingBox),
    /// Before it: its 8 corners, which the engine makes a box around.
    Corners([Vector; 8]),
}

impl Default for TerrainSectorBounds {
    fn default() -> Self {
        TerrainSectorBounds::Box(BoundingBox::default())
    }
}

impl TerrainSectorBounds {
    /// The box, as the engine has it once it's loaded.
    pub fn bounding_box(&self) -> BoundingBox {
        match self {
            TerrainSectorBounds::Box(b) => *b,
            TerrainSectorBounds::Corners(corners) => {
                let (mut min, mut max) = (corners[0], corners[0]);
                for c in corners {
                    min = Vector {
                        x: min.x.min(c.x),
                        y: min.y.min(c.y),
                        z: min.z.min(c.z),
                    };
                    max = Vector {
                        x: max.x.max(c.x),
                        y: max.y.max(c.y),
                        z: max.z.max(c.z),
                    };
                }
                BoundingBox {
                    min,
                    max,
                    is_valid: 1,
                }
            }
        }
    }
}

/// `UTerrainSector`'s native data.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TerrainSector {
    /// Before version 94: the bounds it had as a primitive, which the
    /// engine skips.
    pub old_bounds: Option<(BoundingBox, Sphere)>,
    /// Its `TerrainInfo`.
    pub info: ObjectRef,
    pub quads_x: i32,
    pub quads_y: i32,
    /// Where its quads start in the terrain's.
    pub offset_x: i32,
    pub offset_y: i32,
    pub bounds: TerrainSectorBounds,
    pub light_infos: Vec<TerrainSectorLightInfo>,
    /// Before version 89: a vertex stream, which the engine skips.
    pub old_stream: Option<ObjectRef>,
    /// Before version 117: a colour stream, which the engine skips.
    pub old_colors: Option<ColorStream>,
}

impl Serialize for TerrainSector {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        if ar.version() < TERRAIN_SECTOR_PRIMITIVE_VERSION {
            let (bounds, sphere) = self.old_bounds.get_or_insert_default();
            bounds.serialize(ar)?;
            sphere.serialize(ar)?;
        }
        self.info.serialize(ar)?;
        ar.i32(&mut self.quads_x, "terrain sector")?;
        ar.i32(&mut self.quads_y, "terrain sector")?;
        ar.i32(&mut self.offset_x, "terrain sector")?;
        ar.i32(&mut self.offset_y, "terrain sector")?;
        // Bounds of the other form than the version's (from a sector made
        // for another version) are written as zeros of this one's.
        if ar.version() < TERRAIN_SECTOR_BOX_VERSION {
            let mut corners = match self.bounds {
                TerrainSectorBounds::Corners(corners) => corners,
                TerrainSectorBounds::Box(_) => [Vector::default(); 8],
            };
            for corner in &mut corners {
                corner.serialize(ar)?;
            }
            self.bounds = TerrainSectorBounds::Corners(corners);
        } else {
            let mut bounds = match self.bounds {
                TerrainSectorBounds::Box(bounds) => bounds,
                TerrainSectorBounds::Corners(_) => BoundingBox::default(),
            };
            bounds.serialize(ar)?;
            self.bounds = TerrainSectorBounds::Box(bounds);
        }
        self.light_infos.serialize(ar)?;
        if ar.version() < TERRAIN_SECTOR_STREAM_VERSION {
            self.old_stream
                .get_or_insert(ObjectRef::Null)
                .serialize(ar)?;
        }
        if ar.version() < TERRAIN_SECTOR_BOX_VERSION {
            self.old_colors.get_or_insert_default().serialize(ar)?;
        }
        Ok(())
    }
}
