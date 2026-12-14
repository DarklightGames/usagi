//! Karma physics properties: `UKMeshProps`'s native data, and the
//! collision shapes in it (`Engine/Inc/KTypes.h`).

use crate::Result;
use crate::archive::{Archive, Serialize};
use crate::geometry::{Matrix, Vector};

/// From this version, an aggregate has convex hulls, and its spheres once.
pub const KARMA_CONVEX_VERSION: u16 = 113;

/// `FKSphereElem`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct KSphere {
    pub transform: Matrix,
    pub radius: f32,
}
fields!(KSphere { transform, radius });

/// `FKBoxElem`: its length (not its radius) along each axis.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct KBox {
    pub transform: Matrix,
    pub x: f32,
    pub y: f32,
    pub z: f32,
}
fields!(KBox { transform, x, y, z });

/// `FKCylinderElem`: its radius and its whole height.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct KCylinder {
    pub transform: Matrix,
    pub radius: f32,
    pub height: f32,
}
fields!(KCylinder {
    transform,
    radius,
    height
});

/// `FKConvexElem`, as stored: its vertices. Its planes aren't stored; the
/// engine works them out.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct KConvex {
    pub transform: Matrix,
    pub vertices: Vec<Vector>,
}
fields!(KConvex {
    transform,
    vertices
});

/// `FKAggregateGeom`: a body's collision shapes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct KAggregateGeom {
    /// Before version 113, the spheres are stored twice, before and after
    /// the boxes, and the engine keeps the second: these are the first.
    pub old_spheres: Option<Vec<KSphere>>,
    pub spheres: Vec<KSphere>,
    pub boxes: Vec<KBox>,
    pub cylinders: Vec<KCylinder>,
    /// From version 113.
    pub convex: Option<Vec<KConvex>>,
}

impl Serialize for KAggregateGeom {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        if ar.version() < KARMA_CONVEX_VERSION {
            self.old_spheres.get_or_insert_default().serialize(ar)?;
            self.boxes.serialize(ar)?;
            self.spheres.serialize(ar)?;
            self.cylinders.serialize(ar)
        } else {
            self.spheres.serialize(ar)?;
            self.boxes.serialize(ar)?;
            self.cylinders.serialize(ar)?;
            self.convex.get_or_insert_default().serialize(ar)
        }
    }
}

/// `UKMeshProps`'s native data: a mesh's Karma mass properties and shapes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct KMeshProps {
    /// The symmetric inertia tensor's upper half: `[0 1 2; 1 3 4; 2 4 5]`.
    pub inertia_tensor: [f32; 6],
    /// The centre of mass, from the mesh's origin.
    pub com_offset: Vector,
    pub geometry: KAggregateGeom,
}

impl Serialize for KMeshProps {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        for value in &mut self.inertia_tensor {
            ar.f32(value, "Karma properties")?;
        }
        self.com_offset.serialize(ar)?;
        self.geometry.serialize(ar)
    }
}
