//! Writing an export's data again, through the types that read it.
//!
//! Some export data holds absolute file offsets (see
//! [`LazyArray`](crate::archive::LazyArray)), so data can't be moved by
//! copying it. [`Package::resave`] reads an export's data with the type the
//! engine would, and writes it as it would be if it were at a given offset.
//! Anything it can't read with a type is an error, not a copy.

use std::sync::Arc;

use crate::archive::{Archive, Loader, Saver, Serialize};
use crate::class::{
    Const, Enum, Function, PropertyDecl, PropertyKind, State, StateFrame, Struct, TextBuffer,
};
use crate::{ConvexVolume, Property, Value, properties};
use crate::{
    Error, KMeshProps, MeshAnimation, Model, ObjectRef, Package, Packages, Palette, Polys, Result,
    SkeletalMesh, Sound, SoundGroup, StaticMesh, StaticMeshInstance, TerrainSector, VertMesh,
};
use crate::{Font, Level, ProceduralSound, StructRef, TerrainInfo};

/// Where the declarations of tagged properties can be found, if anywhere,
/// and the package they're for.
type Schema<'a> = Option<(&'a Packages, &'a Arc<Package>)>;

/// Reads an export's native data, from where it starts, and writes it.
pub(crate) type Native = fn(&Package, &mut Saver, usize, usize) -> Result<()>;

/// What an export's data was written from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resaved {
    /// The export has no data.
    Empty,
    /// Tagged properties and nothing after them. They hold no absolute
    /// offsets, so they're copied.
    Tagged,
    /// Tagged properties, copied, and then native data written by the type
    /// of this name (`Engine.Texture`, ...).
    Native(&'static str),
    /// A class: its native data written by its type, then its default
    /// properties, copied.
    Class,
}

impl Package {
    /// Export `export`'s data, written again as it would be at
    /// `file_offset` in a file, and what it was written from.
    ///
    /// The data is read with the type of the export's class and written
    /// back, so the offsets in it come out right wherever it is. If it's
    /// where it is now (`file_offset` is the export's `serial_offset`), the
    /// result is the data as it is.
    ///
    /// Tagged properties are copied, and they must be all there is, or all
    /// that comes before what a type reads. Where they end is worked out as
    /// [`Package::properties`] does, which guesses at some arrays; use
    /// [`Packages::resave`] to read them by their declarations.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidData`] if the data is malformed, and
    /// [`Error::Unwritable`] if it has data after its tagged properties
    /// that no type reads (a class with no type yet, or a subclass with
    /// more than its superclass has), or the type didn't read all of it.
    ///
    /// # Panics
    ///
    /// If `export` is out of range.
    pub fn resave(&self, export: usize, file_offset: usize) -> Result<(Resaved, Vec<u8>)> {
        self.resave_in(None, export, file_offset)
    }

    fn resave_in(
        &self,
        schema: Schema,
        export: usize,
        file_offset: usize,
    ) -> Result<(Resaved, Vec<u8>)> {
        let data = self.export_data(export);
        if data.is_empty() {
            return Ok((Resaved::Empty, Vec::new()));
        }
        let mut ar =
            Saver::new(self.summary.version(), self.summary.licensee_version()).at(file_offset);

        let (frame, start) = self.state_frame(export)?;
        if let Some(frame) = frame {
            ar.put::<StateFrame>(frame);
        }

        let class = (self.exports()[export].class == ObjectRef::Null)
            .then(|| self.class(export))
            .transpose()?;
        let mut properties = match schema {
            Some((packages, package)) => packages.properties(package, export),
            None => self.properties(export),
        }
        .expect("the state frame and class it starts after were read above");
        for property in properties.by_ref() {
            property?;
        }
        let end = properties.offset();
        if let Some((class, defaults)) = class {
            ar.put(class);
            self.check_end(export, "its default properties", end)?;
            ar.put_bytes(&data[defaults..]);
            return Ok((Resaved::Class, ar.into_bytes()));
        }

        ar.put_bytes(&data[start..end]);
        let class = self.reference_class(export);
        // The class, then its superclasses: a class that adds nothing to
        // how its superclass is saved (a `Cubemap` is saved as a `Texture`)
        // is written as the nearest one that has a type.
        let chain = self.class_chain(schema, export);
        let native = chain.iter().find_map(|class| native_type(class));
        if let Some((name, resave)) = native {
            resave(self, &mut ar, export, end)?;
            return Ok((Resaved::Native(name), ar.into_bytes()));
        }

        // Property declarations: `Core.IntProperty` and the like.
        let kind = class
            .get(..5)
            .filter(|prefix| prefix.eq_ignore_ascii_case("core."))
            .and_then(|_| PropertyKind::of_class(&class[5..]));
        if let Some(kind) = kind {
            let mut loader = Loader::new(self, data).at(self.file_offset(export));
            loader.seek(end);
            let mut declaration = PropertyDecl {
                kind,
                ..PropertyDecl::default()
            };
            declaration
                .serialize(&mut loader)
                .map_err(properties::data_error)?;
            self.check_end(export, "Core.Property", loader.pos())?;
            ar.put(declaration);
            return Ok((Resaved::Native("Core.Property"), ar.into_bytes()));
        }

        self.check_end(export, "its tagged properties", end)?;
        Ok((Resaved::Tagged, ar.into_bytes()))
    }

    /// A texture's mipmaps (see [`Package::texture`]), written again.
    fn resave_texture(&self, ar: &mut Saver, export: usize, start: usize) -> Result<()> {
        let (texture, end) = self.texture(export, start)?;
        self.check_end(export, "Engine.Texture", end)?;
        ar.put(texture);
        Ok(())
    }

    /// Reads native data as a `T`, which must be all that's left of the
    /// export's data, and writes it.
    fn resave_native<T: Serialize>(
        &self,
        ar: &mut Saver,
        export: usize,
        start: usize,
    ) -> Result<()> {
        let (value, end) = self.read_native::<T>(export, start)?;
        self.check_end(export, &self.reference_class(export), end)?;
        ar.put(value);
        Ok(())
    }

    /// Checks that reading `what` reached the end of the export's data.
    fn check_end(&self, export: usize, what: &str, end: usize) -> Result<()> {
        let len = self.export_data(export).len();
        if end == len {
            return Ok(());
        }
        Err(Error::Unwritable(format!(
            "{} has {} bytes after {} that no type reads",
            self.reference(ObjectRef::Export(export)),
            len.saturating_sub(end),
            what
        )))
    }

    /// The paths of an export's class and, if the declarations can be found,
    /// its superclasses, nearest first.
    fn class_chain(&self, schema: Schema, export: usize) -> Vec<String> {
        let mut chain = vec![self.reference_class(export)];
        if let Some((packages, package)) = schema {
            let mut class = match packages.class_of(package, export) {
                Some(StructRef::Script(scope)) => Some(scope),
                _ => None,
            };
            while let Some(scope) = class {
                let path = scope
                    .package
                    .full_path(ObjectRef::Export(scope.export))
                    .unwrap_or_default();
                if !chain.contains(&path) {
                    chain.push(path);
                }
                class = packages.superclass(&scope).flatten();
            }
        }
        chain
    }

    /// The path of an export's class, with its package: `Engine.Texture`.
    fn reference_class(&self, export: usize) -> String {
        self.full_path(self.exports()[export].class)
            .unwrap_or_default()
    }

    fn file_offset(&self, export: usize) -> usize {
        self.exports()[export].serial_offset.unwrap_or(0) as usize
    }
}

/// What a value is if it's bytes read without knowing what's in them
/// (a struct stored in binary, an array whose elements' type isn't
/// known), anywhere in it.
fn raw_value(value: &Value) -> Option<&'static str> {
    match value {
        Value::Raw(_) => Some("value"),
        Value::Array { .. } => Some("array"),
        Value::Struct(properties) => properties.iter().find_map(|p| raw_value(&p.value)),
        Value::StructArray(elements) => elements.iter().flatten().find_map(|p| raw_value(&p.value)),
        Value::List(values) => values.iter().find_map(raw_value),
        _ => None,
    }
}

/// The type that writes the native data of a class (`Engine.Texture`, in any
/// case), and its name, if there is one.
fn native_type(class: &str) -> Option<(&'static str, Native)> {
    match class.to_ascii_lowercase().as_str() {
        "engine.texture" => Some(("Engine.Texture", Package::resave_texture)),
        "engine.palette" => Some(("Engine.Palette", Package::resave_native::<Palette>)),
        "engine.sound" => Some(("Engine.Sound", Package::resave_native::<Sound>)),
        "engine.soundgroup" => Some(("Engine.SoundGroup", Package::resave_native::<SoundGroup>)),
        "engine.polys" => Some(("Engine.Polys", Package::resave_native::<Polys>)),
        "engine.model" => Some(("Engine.Model", Package::resave_native::<Model>)),
        "engine.staticmesh" => Some(("Engine.StaticMesh", Package::resave_native::<StaticMesh>)),
        "engine.staticmeshinstance" => Some((
            "Engine.StaticMeshInstance",
            Package::resave_native::<StaticMeshInstance>,
        )),
        "engine.convexvolume" => Some((
            "Engine.ConvexVolume",
            Package::resave_native::<ConvexVolume>,
        )),
        "engine.vertmesh" => Some(("Engine.VertMesh", Package::resave_native::<VertMesh>)),
        "engine.skeletalmesh" => Some((
            "Engine.SkeletalMesh",
            Package::resave_native::<SkeletalMesh>,
        )),
        "engine.meshanimation" => Some((
            "Engine.MeshAnimation",
            Package::resave_native::<MeshAnimation>,
        )),
        "engine.kmeshprops" => Some(("Engine.KMeshProps", Package::resave_native::<KMeshProps>)),
        "engine.terrainsector" => Some((
            "Engine.TerrainSector",
            Package::resave_native::<TerrainSector>,
        )),
        "core.textbuffer" => Some(("Core.TextBuffer", Package::resave_native::<TextBuffer>)),
        "core.enum" => Some(("Core.Enum", Package::resave_native::<Enum>)),
        "core.const" => Some(("Core.Const", Package::resave_native::<Const>)),
        "core.struct" => Some(("Core.Struct", Package::resave_native::<Struct>)),
        "core.state" => Some(("Core.State", Package::resave_native::<State>)),
        "core.function" => Some(("Core.Function", Package::resave_native::<Function>)),
        "engine.proceduralsound" => Some((
            "Engine.ProceduralSound",
            Package::resave_native::<ProceduralSound>,
        )),
        "engine.font" => Some(("Engine.Font", Package::resave_native::<Font>)),
        "engine.level" => Some(("Engine.Level", Package::resave_native::<Level>)),
        "engine.terraininfo" => Some(("Engine.TerrainInfo", Package::resave_native::<TerrainInfo>)),
        _ => None,
    }
}

/// What an export's data is made of, read so that it can be written into
/// another package (see [`PackageEditor::merge`](crate::PackageEditor::merge)):
/// its tagged properties, read by their declarations, and the type that
/// writes its native data, with where that starts. Both have been read
/// once, so writing them can't fail.
pub(crate) struct Parts {
    /// Whether it has no data at all.
    pub(crate) empty: bool,
    /// Its state frame, if it has one (`RF_HasStack`: an actor in a map).
    pub(crate) frame: Option<StateFrame>,
    pub(crate) tags: Vec<Property>,
    pub(crate) native: Option<(Native, usize)>,
}

impl Packages {
    /// Export `export` of `package`, read as [`Parts`].
    ///
    /// # Errors
    ///
    /// [`Error::InvalidData`] if the data is malformed, and
    /// [`Error::Unwritable`] if it's what can't be moved to another package
    /// this way: a class, a property declaration, data after its tags that
    /// no type reads, or a tag whose value is bytes that may hold names or
    /// objects.
    pub(crate) fn parts(&self, package: &Arc<Package>, export: usize) -> Result<Parts> {
        let what = || package.reference(ObjectRef::Export(export));
        let unwritable = |why: &str| Error::Unwritable(format!("{} {why}", what()));
        if package.export_data(export).is_empty() {
            return Ok(Parts {
                empty: true,
                frame: None,
                tags: Vec::new(),
                native: None,
            });
        }
        if package.exports()[export].class == ObjectRef::Null {
            return Err(unwritable("is a class"));
        }
        let (frame, _) = package.state_frame(export)?;
        let mut properties = self
            .properties(package, export)
            .expect("the state frame they start after was read above");
        let mut tags = Vec::new();
        for property in properties.by_ref() {
            let property = property?;
            if let Some(raw) = raw_value(&property.value) {
                return Err(unwritable(&format!(
                    "has a {} {raw} whose bytes may hold names or objects",
                    property.name
                )));
            }
            tags.push(property);
        }
        let end = properties.offset();
        let chain = package.class_chain(Some((self, package)), export);
        let native = chain.iter().find_map(|class| native_type(class));
        if native.is_none() {
            let class = package.reference_class(export);
            if class
                .get(..5)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("core."))
                && PropertyKind::of_class(&class[5..]).is_some()
            {
                return Err(unwritable("is a property declaration"));
            }
            package.check_end(export, "its tagged properties", end)?;
        }
        // Read once now, so that writing it can't fail.
        if let Some((_, write)) = native {
            let summary = &package.summary;
            write(
                package,
                &mut Saver::new(summary.version(), summary.licensee_version()),
                export,
                end,
            )?;
        }
        Ok(Parts {
            empty: false,
            frame,
            tags,
            native: native.map(|(_, write)| (write, end)),
        })
    }

    /// As [`Package::resave`], with the end of the tagged properties found
    /// by reading them by their declarations (see
    /// [`Packages::properties`]), as the engine does, rather than guessed.
    ///
    /// # Errors
    ///
    /// As [`Package::resave`].
    ///
    /// # Panics
    ///
    /// If `export` is out of range.
    pub fn resave(
        &self,
        package: &Arc<Package>,
        export: usize,
        file_offset: usize,
    ) -> Result<(Resaved, Vec<u8>)> {
        package.resave_in(Some((self, package)), export, file_offset)
    }
}
