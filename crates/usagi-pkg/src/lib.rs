//! Reads Unreal Engine 2 package files (`.u`, `.utx`, `.usx`, `.ukx`,
//! `.uax`, `.ut2`, ...), as written by UT2004 and other UE2 games, and their
//! `.uz2` compressed form.
//!
//! The format is described in `docs/PACKAGE_FORMAT.md` in the repository.
//! The summary and the name, import and export tables are read, and in each
//! export's data, its tagged properties ([`Package::properties`]) and, for
//! classes, states, functions, structs, property declarations and the like,
//! its native data ([`Package::class`], [`Package::read_native`]), and
//! textures' and sounds' ([`Package::texture`], [`Texture`], [`Sound`]).
//!
//! Native data is read and written by one function per type, as the engine
//! does ([`archive::Serialize`]), so what's read can be written back the
//! same. [`Packages`] finds the packages a package refers to, and reads
//! tagged properties by their declarations ([`Packages::properties`]).
//! [`diff`] compares two versions of a package. [`Package::to_bytes`] writes
//! one back, byte for byte when nothing has changed.
//!
//! ```no_run
//! let package = usagi_pkg::Package::read("System/Engine.u".as_ref())?;
//! println!("version {}", package.summary.version());
//! # Ok::<(), usagi_pkg::Error>(())
//! ```

/// Implements [`archive::Serialize`] for a struct by serializing its fields
/// in order, as the engine's `operator<<` for it does.
macro_rules! fields {
    ($t:ty { $($field:ident),* }) => {
        impl $crate::archive::Serialize for $t {
            fn serialize(&mut self, ar: &mut dyn $crate::archive::Archive) -> $crate::Result<()> {
                $(self.$field.serialize(ar)?;)*
                Ok(())
            }
        }
    };
}

pub mod archive;
mod bsp;
mod class;
mod crc;
mod declaration;
pub mod diff;
pub mod disasm;
mod edit;
mod editor;
mod error;
mod flags;
mod geometry;
mod karma;
mod level;
mod media;
mod mesh;
mod native;
mod package;
mod packages;
mod pattern;
mod properties;
mod reader;
mod resave;
pub mod script;
mod static_mesh;
mod summary;
mod tables;
mod tagged;
mod terrain;
pub mod uz2;
pub mod volatile;

pub use bsp::{
    BspNode, BspSection, BspSurf, BspVertex, Index, LIGHT_MAP_STATIC_TEXTURE_VERSION, Leaf,
    LightBitmap, LightMap, LightMapTexture, MAX_ZONES, MODEL_MIN_VERSION, Model,
    NODE_INCLUSIVE_SPHERE_VERSION, Plane, StaticLightMapTexture, Vert, ZoneProperties,
};
pub use class::{
    Class, Const, Dependency, Enum, Field, Function, PropertyDecl, PropertyKind, State, StateFrame,
    Struct, TextBuffer,
};
pub use crc::str_crc;
pub use edit::{set_package_flags, set_package_flags_in};
pub use editor::{Changes, PackageEditor, Pick, Reorder, Sequence};
pub use error::{Error, Result};
pub use flags::{ObjectFlags, PackageFlags};
pub use geometry::{
    BoundingBox, Coords, Matrix, POLY_LIGHT_MAP_SCALE_VERSION, POLY_MAX_VERTICES, POLY_PAN_VERSION,
    Poly, Polys, Quat, Rotator, SPHERE_RADIUS_VERSION, Sphere, Vector,
};
pub use karma::{
    KARMA_CONVEX_VERSION, KAggregateGeom, KBox, KConvex, KCylinder, KMeshProps, KSphere,
};
pub use level::{LEVEL_MIN_VERSION, LEVEL_TEXT_BLOCKS, Level, TravelItem, Url};
pub use media::{
    Color, FONT_LICENSEE_VERSION, FONT_REMAP_VERSION, Font, FontCharacter, Mipmap,
    PALETTE_ALPHA_VERSION, Palette, ProceduralSound, RemappedCharacter,
    SOUND_GROUP_SOUNDS_LICENSEE_VERSION, Sound, SoundGroup, TEXTURE_MIPS_VERSION, Texture,
    TextureFormat, TextureSpec,
};
pub use mesh::{
    ANIM_BOOKMARK_VERSION, ANIM_NOTIFY_OBJECT_VERSION, AnalogTrack, AnimMeshVertex, AnimNotify,
    AnimSeq, BONE_BLOCK_EXTENT_VERSION, BONE_BLOCK_KARMA_VERSION, BoneInfluence, BoneShape, Bool,
    ImpostorProps, JointPos, LOD_MESH_MIN_VERSION, LodMesh, MESH_AUTHENTICATION_VERSION,
    MESH_COLLISION_STATIC_MESH_VERSION, MESH_COLLISION_VERSION, MeshAnimation, MeshBone,
    MeshCollision, MeshFace, MeshMaterial, MeshUv, MeshWedge, MotionChunk, NamedBone, Primitive,
    RawIndexBuffer, SkelMeshSection, SkeletalMesh, SkinPoint, SkinVertexStream, StaticLodModel,
    Triangle, VertInfluence, WeightIndex,
};
pub use native::{NATIVE_CLASSES, NativeStruct, native_class};
pub use package::{Package, package_name};
pub use packages::{
    Decl, ExportIndex, FunctionDecl, Lookup, Packages, Request, Scope, SearchPath, StructRef, Type,
};
pub use pattern::ObjectPattern;
pub use properties::{
    Properties, Property, PropertyType, Reading, TAGGED_STRUCTS_LICENSEE_VERSION, Value,
};
pub use resave::Resaved;
pub use static_mesh::{
    AnimMeshVertexStream, ColorStream, ConvexVolume, ConvexVolumeEdge, ConvexVolumeFace, KDopNode,
    KDopTree, KDopTriangle, SMOOTHING_THRESHOLD_LICENSEE, STATIC_MESH_INSTANCE_MIN_VERSION,
    STATIC_MESH_MAX_UVS, STATIC_MESH_MIN_VERSION, StaticMesh, StaticMeshInstance,
    StaticMeshLightInfo, StaticMeshSection, StaticMeshTriangle, StaticMeshVertex,
    StaticMeshVertexStream, UvStream, VertMesh,
};
pub use summary::{
    Generation, Guid, Heritage, PACKAGE_FILE_TAG, Summary, TRIPWIRE_PACKAGE_FILE_TAG,
};
pub use tables::{Export, Import, NameEntry, ObjectRef};
pub use tagged::{Names, write_properties};
pub use terrain::{
    TERRAIN_INFO_COLORS_VERSION, TERRAIN_INFO_MIN_VERSION, TERRAIN_SECTOR_BOX_VERSION,
    TERRAIN_SECTOR_PRIMITIVE_VERSION, TERRAIN_SECTOR_STREAM_VERSION, TerrainInfo, TerrainNormals,
    TerrainSector, TerrainSectorBounds, TerrainSectorLightInfo,
};
