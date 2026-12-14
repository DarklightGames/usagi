//! Classes and structs the engine declares in C++ alone: no package exports
//! them, so a package's imports of them don't resolve, and their properties'
//! declarations are made by the class's `StaticConstructor` when the engine
//! starts. Without them, those properties' tags can't be read as the engine
//! reads them.
//!
//! To add one, add it to [`NATIVE_CLASSES`], transcribed from its
//! `StaticConstructor` and its `DECLARE_CLASS` (for the class it extends),
//! citing where they are in the engine's source.

use std::sync::{Arc, LazyLock};

use crate::packages::{CPF_EDIT, CPF_EDIT_CONST_ARRAY, Decl, StructRef, Type};
use crate::properties::Value;

/// A class or struct declared in C++.
#[derive(Debug, PartialEq)]
pub struct NativeStruct {
    /// `Engine.StaticMesh`; a struct's is its class's and its own
    /// (`Engine.StaticMesh.StaticMeshMaterial`).
    pub path: &'static str,
    /// The class it extends, `Package.Class`; `None` for a struct.
    pub superclass: Option<&'static str>,
    /// Its own properties, in the order the engine goes through them (the
    /// reverse of their declarations': `UStruct::AddCppProperty` adds each
    /// to the front).
    pub properties: Vec<Arc<Decl>>,
    /// The defaults its `StaticConstructor` sets that aren't zero.
    pub defaults: Vec<(&'static str, Value)>,
    /// Its `HideCategories`.
    pub hide_categories: &'static [&'static str],
}

impl NativeStruct {
    /// Its name, the last part of its path.
    pub fn name(&self) -> &'static str {
        self.path.rsplit('.').next().expect("split gives one")
    }
}

/// A property declared with `CPP_PROPERTY` and no category, as they all are.
fn property(name: &str, flags: u32, ty: Type) -> Arc<Decl> {
    Arc::new(Decl {
        name: name.to_string(),
        array_dim: 1,
        flags,
        category: "None".to_string(),
        comment: None,
        ty,
    })
}

/// Every class declared in C++ alone that has properties, and the classes
/// they extend.
pub static NATIVE_CLASSES: LazyLock<Vec<Arc<NativeStruct>>> = LazyLock::new(|| {
    // `UStaticMesh::StaticConstructor` (`Engine/Src/UnStaticMesh.cpp`).
    let material = Arc::new(NativeStruct {
        path: "Engine.StaticMesh.StaticMeshMaterial",
        superclass: None,
        properties: vec![
            property("EnableCollision", CPF_EDIT, Type::Bool),
            property(
                "Material",
                CPF_EDIT,
                Type::Object {
                    class: Some("Engine.Material".to_string()),
                    meta_class: None,
                },
            ),
        ],
        defaults: Vec::new(),
        hide_categories: &[],
    });
    let static_mesh = NativeStruct {
        path: "Engine.StaticMesh",
        // `DECLARE_CLASS(UStaticMesh,UPrimitive,...)`
        // (`Engine/Inc/UnStaticMesh.h`).
        superclass: Some("Engine.Primitive"),
        properties: vec![
            property(
                "Materials",
                CPF_EDIT | CPF_EDIT_CONST_ARRAY,
                Type::Array(Box::new(Type::Struct(
                    "StaticMeshMaterial".to_string(),
                    Some(StructRef::Native(material)),
                ))),
            ),
            property("UseVertexColor", CPF_EDIT, Type::Bool),
            property("UseSimpleKarmaCollision", CPF_EDIT, Type::Bool),
            property("UseSimpleBoxCollision", CPF_EDIT, Type::Bool),
            property("UseSimpleLineCollision", CPF_EDIT, Type::Bool),
        ],
        defaults: vec![
            ("UseSimpleBoxCollision", Value::Bool(true)),
            ("UseSimpleKarmaCollision", Value::Bool(true)),
        ],
        hide_categories: &["Object"],
    };
    // `DECLARE_CLASS(UPrimitive,UObject,0,Engine)` (`Engine/Inc/UnPrim.h`):
    // no properties of its own.
    let primitive = NativeStruct {
        path: "Engine.Primitive",
        superclass: Some("Core.Object"),
        properties: Vec::new(),
        defaults: Vec::new(),
        hide_categories: &[],
    };
    // Classes with no properties of their own, which scripts name as types:
    // none has a `StaticConstructor` (`Engine/Src/UnFont.cpp`,
    // `UnMesh.cpp`, `UnLodMesh.cpp`, `UnVertMesh.cpp`, `UnSkeletalMesh.cpp`).
    let bare = |path, superclass| NativeStruct {
        path,
        superclass: Some(superclass),
        properties: Vec::new(),
        defaults: Vec::new(),
        hide_categories: &[],
    };
    vec![
        Arc::new(static_mesh),
        Arc::new(primitive),
        // `DECLARE_CLASS(UMesh,UPrimitive,0,Engine)` (`Engine/Inc/UnMesh.h`).
        Arc::new(bare("Engine.Mesh", "Engine.Primitive")),
        // `DECLARE_CLASS(ULodMesh,UMesh,...)` (`Engine/Inc/UnLodMesh.h`).
        Arc::new(bare("Engine.LodMesh", "Engine.Mesh")),
        // `DECLARE_CLASS(USkeletalMesh,ULodMesh,...)`
        // (`Engine/Inc/UnSkeletalMesh.h`).
        Arc::new(bare("Engine.SkeletalMesh", "Engine.LodMesh")),
        // `DECLARE_CLASS(UVertMesh,ULodMesh,0,Engine)` (`Engine/Inc/UnVertMesh.h`).
        Arc::new(bare("Engine.VertMesh", "Engine.LodMesh")),
        // `DECLARE_CLASS(UMeshAnimation,UObject,CLASS_SafeReplace,Engine)`
        // (`Engine/Inc/UnSkeletalMesh.h`): `MeshAnimation'Pkg.Anims'` in code.
        Arc::new(bare("Engine.MeshAnimation", "Core.Object")),
        // `DECLARE_CLASS(UField,UObject,0,Core)` and `UEnum` (`Core/Inc/UnClass.h`).
        Arc::new(bare("Core.Field", "Core.Object")),
        Arc::new(bare("Core.Enum", "Core.Field")),
        // Classes the engine declares in C++ for objects scripts refer to
        // (`DECLARE_CLASS` in `Engine/Inc/UnLevel.h`, `UnCamera.h`,
        // `UnRenderResource.h`, `UnTerrain.h` and `UnFluidSurface.h`).
        Arc::new(bare("Engine.LevelBase", "Core.Object")),
        Arc::new(bare("Engine.Level", "Engine.LevelBase")),
        Arc::new(bare("Engine.Client", "Core.Object")),
        Arc::new(bare("Engine.RenderResource", "Core.Object")),
        Arc::new(bare("Engine.VertexStreamBase", "Engine.RenderResource")),
        Arc::new(bare("Engine.VertexBuffer", "Engine.VertexStreamBase")),
        Arc::new(bare("Engine.TerrainSector", "Core.Object")),
        Arc::new(bare("Engine.FluidSurfacePrimitive", "Engine.Primitive")),
        Arc::new(bare("Engine.Model", "Engine.Primitive")),
        Arc::new(bare("Engine.ConvexVolume", "Engine.Primitive")),
        Arc::new(bare("Engine.StaticMeshInstance", "Core.Object")),
        Arc::new(bare("Engine.MeshInstance", "Engine.Primitive")),
        Arc::new(bare("Engine.TerrainPrimitive", "Engine.Primitive")),
        Arc::new(bare("Engine.IndexBuffer", "Engine.RenderResource")),
        Arc::new(bare("Engine.PendingLevel", "Core.Object")),
        Arc::new(bare("Engine.AudioSubsystem", "Core.Subsystem")),
        Arc::new(bare("Engine.RenderDevice", "Core.Subsystem")),
        // `DECLARE_ABSTRACT_CLASS(UProperty,UField,...)` (`Core/Inc/UnType.h`).
        Arc::new(bare("Core.Property", "Core.Field")),
        // `DECLARE_CLASS(UViewport,UPlayer,...)` (`Engine/Inc/UnCamera.h`).
        Arc::new(bare("Engine.Viewport", "Engine.Player")),
        // `DECLARE_ABSTRACT_CLASS(UNetConnection,UPlayer,...)`
        // (`Engine/Inc/UnConn.h`): `NetConnection(PC.Player)` tells a
        // remote player from a local one.
        Arc::new(bare("Engine.NetConnection", "Engine.Player")),
        // `DECLARE_CLASS(UFont,UObject,0,Engine)` (`Engine/Inc/UnTex.h`).
        Arc::new(bare("Engine.Font", "Core.Object")),
    ]
});

/// The class declared in C++ alone at `path` (`Engine.StaticMesh`, in any
/// case).
pub fn native_class(path: &str) -> Option<Arc<NativeStruct>> {
    NATIVE_CLASSES
        .iter()
        .find(|class| class.path.eq_ignore_ascii_case(path))
        .cloned()
}
