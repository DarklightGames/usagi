//! Changing a package: adding names, imports and exports, then writing the
//! whole package again.
//!
//! Adding names moves every export's data, and some of that data has
//! absolute file offsets inside it (`LazyArray`). So nothing is moved by
//! copying: [`PackageEditor::to_bytes`] lays the package out as the engine
//! does and writes each export's data again through its type
//! ([`Packages::resave`]) at the offset it gets, and each new export's data
//! is made for the offset it gets. What can't be written again is refused
//! ([`Error::Unwritable`]), never copied.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

mod compose;

pub(crate) use compose::canonical_native;
pub use compose::{Pick, Sequence};

use crate::archive::{NameRef, SaveHooks, Saver};
use crate::resave::Parts;
use crate::tables::Tables;
use crate::write_properties;
use crate::{
    Error, Export, Generation, Guid, Import, NameEntry, Names, ObjectFlags, ObjectRef, Package,
    PackageFlags, Packages, Result, Summary, uz2,
};

/// The flags of a name the editor adds: `RF_Public` and the three
/// `RF_LoadFor*` flags, which the engine loads a name for.
const NEW_NAME_FLAGS: u32 = 0x0007_0004;

/// The flags of a group: `RF_Public` and the three `RF_LoadFor*` flags, as
/// the groups of Darkest Hour's texture packages have.
const GROUP_FLAGS: ObjectFlags = ObjectFlags(0x0007_0004);

/// A new order for a package's tables: for each table, the old index of
/// each entry in its new place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reorder {
    pub names: Vec<usize>,
    pub imports: Vec<usize>,
    pub exports: Vec<usize>,
    new_name: Vec<usize>,
    new_import: Vec<usize>,
    new_export: Vec<usize>,
}

impl Reorder {
    /// The orders: `names[i]` is the old index of new name `i`, and so on.
    pub fn new(names: Vec<usize>, imports: Vec<usize>, exports: Vec<usize>) -> Reorder {
        let inverse = |order: &[usize]| {
            let mut inverse = vec![0; order.len()];
            for (new, &old) in order.iter().enumerate() {
                if let Some(slot) = inverse.get_mut(old) {
                    *slot = new;
                }
            }
            inverse
        };
        Reorder {
            new_name: inverse(&names),
            new_import: inverse(&imports),
            new_export: inverse(&exports),
            names,
            imports,
            exports,
        }
    }

    /// Where an object that was `old` is now.
    pub fn object(&self, old: ObjectRef) -> ObjectRef {
        match old {
            ObjectRef::Null => ObjectRef::Null,
            ObjectRef::Export(i) => ObjectRef::Export(self.new_export[i]),
            ObjectRef::Import(i) => ObjectRef::Import(self.new_import[i]),
        }
    }

    /// Where a name that was `old` is now.
    pub fn name(&self, old: NameRef) -> NameRef {
        NameRef(self.new_name[old.0 as usize] as i32)
    }
}

/// Makes the data of a new export, given the file offset it's saved at.
type MakeData = Box<dyn Fn(usize) -> Result<Vec<u8>> + Send + Sync>;
type Version = Box<dyn Fn() -> u64 + Send + Sync>;

/// Where an export's data comes from.
enum Data {
    /// Export `n` of the package being changed, written again.
    Original(usize),
    /// Made when the package is written, once its offset is known.
    New(MakeData),
    /// Made when the package is written, wherever it is, and the same as
    /// long as its version is (see [`PackageEditor::add_versioned`]).
    Versioned(MakeData, Version),
}

/// What [`PackageEditor::snapshot`] keeps from one call to the next: the
/// exports' data, each where it was put the last time it changed, in
/// chunks that don't change once a snapshot has them (each call adds one).
#[derive(Default)]
struct SnapshotCache {
    chunks: Vec<crate::package::Chunk>,
    /// How many bytes the chunks hold.
    len: usize,
    /// For each export, its data's version (if it has one), offset and
    /// size.
    at: Vec<Option<(Option<u64>, usize, usize)>>,
}

impl SnapshotCache {
    /// `size` bytes at `at`, in the chunks or in `pending`, the chunk being
    /// made.
    fn get<'a>(&'a self, pending: &'a [u8], at: usize, size: usize) -> &'a [u8] {
        if at >= self.len {
            return &pending[at - self.len..][..size];
        }
        let i = self.chunks.partition_point(|(base, _)| *base <= at) - 1;
        let (base, bytes) = &self.chunks[i];
        &bytes[at - base..][..size]
    }
}

/// How much of a snapshot's bytes may be data no export uses any more
/// before it's compacted: as much as is used, and this much more.
const SNAPSHOT_SLACK: usize = 1 << 20;

/// How many chunks a snapshot's bytes may be in before they're compacted
/// into one.
const SNAPSHOT_CHUNKS: usize = 256;

/// The package's names, added to as they're asked for, so that tagged
/// properties can be written with names the package doesn't have yet (see
/// [`write_properties`](crate::write_properties)). Adding a name moves the
/// data after it, which the package does when it's written.
impl Names for PackageEditor {
    fn index(&mut self, name: &str) -> Result<i32> {
        Ok(self.name(name) as i32)
    }
}

/// A package that's being changed.
///
/// Names, imports and exports are only ever added, so the index of
/// anything already in the package stays what it is, and what refers to it
/// (object references, names in tagged properties) stays right.
pub struct PackageEditor {
    package: Arc<Package>,
    /// The package's summary. Its counts and offsets are worked out when
    /// the package is written; its GUID, flags and version are as set here.
    pub summary: Summary,
    tables: Tables,
    /// What each export's data is, in step with the export table.
    data: Vec<Data>,
    snapshot: SnapshotCache,
    names: NameIndex,
    /// The versioned exports that may have changed since the last snapshot,
    /// if the editor is told ([`track_changes`](PackageEditor::track_changes)).
    changes: Option<Arc<Changes>>,
}

/// Which versioned exports' data may have changed, as whoever changes them
/// says: a [`snapshot`](PackageEditor::snapshot) then asks only those for
/// their version (see [`PackageEditor::track_changes`]).
#[derive(Debug, Default)]
pub struct Changes {
    marked: std::sync::Mutex<Vec<usize>>,
    all: std::sync::atomic::AtomicBool,
}

impl Changes {
    /// The version of export `export` (its index in the export table) may
    /// have changed.
    pub fn mark(&self, export: usize) {
        self.marked.lock().expect("lock").push(export);
    }

    /// Any export's version may have changed.
    pub fn mark_all(&self) {
        self.all.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Which exports, of `len`, may have changed since this was last asked:
    /// `None` for all of them.
    fn take(&self, len: usize) -> Option<Vec<bool>> {
        let marked = std::mem::take(&mut *self.marked.lock().expect("lock"));
        if self.all.swap(false, std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        let mut changed = vec![false; len];
        for export in marked {
            if let Some(changed) = changed.get_mut(export) {
                *changed = true;
            }
        }
        Some(changed)
    }
}

/// The name table's first index of each name, as it is and with ASCII
/// letters folded to lower case, kept with the table.
#[derive(Default)]
struct NameIndex {
    exact: HashMap<String, usize>,
    folded: HashMap<String, usize>,
}

impl NameIndex {
    fn of(names: &[NameEntry]) -> NameIndex {
        let mut index = NameIndex::default();
        for (i, entry) in names.iter().enumerate() {
            index.add(&entry.name, i);
        }
        index
    }

    fn add(&mut self, name: &str, at: usize) {
        self.exact.entry(name.to_string()).or_insert(at);
        self.folded.entry(name.to_ascii_lowercase()).or_insert(at);
    }
}

impl PackageEditor {
    /// Starts changing `package`, which stays as it is. It needs its
    /// [`name`](Package::name), which `packages` keeps what it works out
    /// about its classes under (a package read from a file has it).
    pub fn new(package: Arc<Package>) -> PackageEditor {
        let tables = package.tables().clone();
        let data = (0..tables.exports.len()).map(Data::Original).collect();
        let mut summary = package.summary.clone();
        summary.guid = Guid::generate();
        PackageEditor {
            summary,
            package,
            names: NameIndex::of(&tables.names),
            tables,
            data,
            snapshot: SnapshotCache::default(),
            changes: None,
        }
    }

    /// Starts a package with nothing in it, named `name` (the engine takes
    /// a package's name from its file's), for a game whose packages have
    /// this `tag` (see [`PACKAGE_FILE_TAG`](crate::PACKAGE_FILE_TAG)),
    /// engine `version` and `licensee` version. It has the flag the engine
    /// gives every package it saves, `AllowDownload`
    /// (`UObject::SavePackage`), and a new GUID.
    ///
    /// # Errors
    ///
    /// [`Error::NotAPackage`] for a tag the engine wouldn't read, and
    /// [`Error::Unwritable`] for a version before 68, whose heritage table
    /// isn't written.
    pub fn create(name: &str, tag: u32, version: u16, licensee: u16) -> Result<PackageEditor> {
        let mut summary = Summary {
            tag,
            file_version: u32::from(version) | u32::from(licensee) << 16,
            package_flags: PackageFlags(0x0001),
            name_count: 0,
            name_offset: 0,
            export_count: 0,
            export_offset: 0,
            import_count: 0,
            import_offset: 0,
            guid: Guid::generate(),
            generations: vec![Generation {
                export_count: 0,
                name_count: 0,
            }],
            heritage: None,
        };
        // The tables are empty, and at the end of the summary.
        let end = u32::try_from(summary.write()?.len()).expect("a summary is small");
        summary.name_offset = end;
        summary.export_offset = end;
        summary.import_offset = end;
        let mut package = Package::from_bytes(&summary.write().expect("it was written before"))?;
        package.name = name.to_string();
        Ok(PackageEditor::new(Arc::new(package)))
    }

    /// Keeps the package's GUID, rather than the new one it's given. The
    /// engine makes a new one each time it saves a package, which is what
    /// tells a game that a package has changed (a client that has the old
    /// one needs the new). Keep it only for a package that's not to be told
    /// from the original.
    pub fn keep_guid(&mut self) {
        self.summary.guid = self.package.summary.guid;
    }

    /// The export in `outer` named `name`, if there is one (names are
    /// case-insensitive). `outer` is [`ObjectRef::Null`] for the package
    /// itself.
    pub fn find_export(&self, outer: ObjectRef, name: &str) -> Option<ObjectRef> {
        self.find_index(outer, name).map(ObjectRef::Export)
    }

    /// [`PackageEditor::find_export`]'s index.
    fn find_index(&self, outer: ObjectRef, name: &str) -> Option<usize> {
        self.tables.exports.iter().position(|export| {
            export.outer == outer && self.name_of(export.object_name).eq_ignore_ascii_case(name)
        })
    }

    /// The group at `path` (`Walls.Brick`: a group `Brick` in a group
    /// `Walls` in the package), with the groups on the way, added if the
    /// package doesn't have them. A group is an export of class
    /// `Core.Package` with `RF_Public` and the `RF_LoadFor*` flags, whose
    /// data is only the `None` that ends its tagged properties. An empty
    /// path is the package itself ([`ObjectRef::Null`]).
    ///
    /// # Errors
    ///
    /// [`Error::Unwritable`] if something on the path is there but isn't a
    /// group (a texture can't have objects in it).
    pub fn group(&mut self, path: &str) -> Result<ObjectRef> {
        let mut outer = ObjectRef::Null;
        for part in path.split('.').filter(|part| !part.is_empty()) {
            let class = self.package_class();
            outer = match self.find_export(outer, part) {
                Some(ObjectRef::Export(i)) if self.tables.exports[i].class == class => {
                    ObjectRef::Export(i)
                }
                Some(_) => {
                    return Err(Error::Unwritable(format!(
                        "{} is there already, and isn't a group",
                        part
                    )));
                }
                None => {
                    let data =
                        write_properties(&[], self).expect("there's nothing in it to refuse");
                    self.add(class, outer, part, GROUP_FLAGS, move |_| Ok(data.clone()))
                }
            };
        }
        Ok(outer)
    }

    /// The import of the class `Core.Package`.
    fn package_class(&mut self) -> ObjectRef {
        let core = self.add_import("Core", "Package", ObjectRef::Null, "Core");
        self.add_import("Core", "Class", core, "Package")
    }

    /// The package being changed, as it was.
    pub fn package(&self) -> &Arc<Package> {
        &self.package
    }

    /// The name table, with what's been added.
    pub fn names(&self) -> &[NameEntry] {
        &self.tables.names
    }

    /// The import table, with what's been added.
    pub fn imports(&self) -> &[Import] {
        &self.tables.imports
    }

    /// The export table, with what's been added. The `serial_size` and
    /// `serial_offset` of its exports are those of the original package
    /// (0 and `None` for new ones): they're worked out when it's written.
    pub fn exports(&self) -> &[Export] {
        &self.tables.exports
    }

    /// The index of a name, added if the package doesn't have it. Names are
    /// case-insensitive, as in the engine: a name that's there in another
    /// case is that one.
    pub fn name(&mut self, name: &str) -> usize {
        match self.find_name(name) {
            Some(index) => index,
            None => {
                self.tables.names.push(NameEntry {
                    name: name.into(),
                    flags: NEW_NAME_FLAGS,
                });
                let at = self.tables.names.len() - 1;
                self.names.add(name, at);
                at
            }
        }
    }

    /// The index of a name the package has.
    pub fn find_name(&self, name: &str) -> Option<usize> {
        self.names
            .exact
            .get(name)
            .or_else(|| self.names.folded.get(&name.to_ascii_lowercase()))
            .copied()
    }

    /// The import of the object `object_name` in `outer`, of class
    /// `class_package.class_name`, added if the package doesn't have it.
    /// `outer` is [`ObjectRef::Null`] for a package.
    ///
    /// # Errors
    ///
    /// [`Error::Unwritable`] if `outer` isn't an import of the package
    /// (an import can only be inside an import).
    pub fn import(
        &mut self,
        class_package: &str,
        class_name: &str,
        outer: ObjectRef,
        object_name: &str,
    ) -> Result<ObjectRef> {
        let valid = match outer {
            ObjectRef::Null => true,
            ObjectRef::Import(i) => i < self.tables.imports.len(),
            ObjectRef::Export(_) => false,
        };
        if !valid {
            return Err(Error::Unwritable(format!(
                "an import can only be in another import of the package, not object {}",
                outer.raw()
            )));
        }
        Ok(self.add_import(class_package, class_name, outer, object_name))
    }

    /// [`PackageEditor::import`], with an `outer` that's known to be right.
    fn add_import(
        &mut self,
        class_package: &str,
        class_name: &str,
        outer: ObjectRef,
        object_name: &str,
    ) -> ObjectRef {
        let wanted = (
            self.name(class_package),
            self.name(class_name),
            self.name(object_name),
        );
        let found = self.tables.imports.iter().position(|import| {
            import.outer == outer
                && (import.class_package, import.class_name, import.object_name) == wanted
        });
        ObjectRef::Import(found.unwrap_or_else(|| {
            self.tables.imports.push(Import {
                class_package: wanted.0,
                class_name: wanted.1,
                outer,
                object_name: wanted.2,
            });
            self.tables.imports.len() - 1
        }))
    }

    /// Adds an export, after the others, and its reference. `data` makes
    /// its data (tagged properties, then its native data) given the file
    /// offset it's saved at, so the absolute offsets inside it come out
    /// right; it's called each time the package is written, and not at all
    /// if it's [`PackageEditor::add_empty`]. The names it uses must be added
    /// first, since adding one moves it.
    pub fn add(
        &mut self,
        class: ObjectRef,
        outer: ObjectRef,
        name: &str,
        flags: ObjectFlags,
        data: impl Fn(usize) -> Result<Vec<u8>> + Send + Sync + 'static,
    ) -> ObjectRef {
        self.push(class, outer, name, flags, Data::New(Box::new(data)))
    }

    /// From now on, a versioned export's
    /// ([`add_versioned`](PackageEditor::add_versioned)) version only
    /// changes when the [`Changes`] returned are told so: a
    /// [`snapshot`](PackageEditor::snapshot) asks only the exports marked
    /// since the last one (and new ones) for their version, rather than
    /// every export.
    pub fn track_changes(&mut self) -> Arc<Changes> {
        let changes = Arc::new(Changes::default());
        changes.mark_all();
        self.changes = Some(Arc::clone(&changes));
        changes
    }

    /// Adds an export as [`add`](PackageEditor::add) does, whose data
    /// doesn't depend on its offset and is the same as long as `version`
    /// returns the same: [`snapshot`](PackageEditor::snapshot) makes it
    /// again only when that changes.
    pub fn add_versioned(
        &mut self,
        class: ObjectRef,
        outer: ObjectRef,
        name: &str,
        flags: ObjectFlags,
        version: impl Fn() -> u64 + Send + Sync + 'static,
        data: impl Fn(usize) -> Result<Vec<u8>> + Send + Sync + 'static,
    ) -> ObjectRef {
        self.push(
            class,
            outer,
            name,
            flags,
            Data::Versioned(Box::new(data), Box::new(version)),
        )
    }

    /// The package as it is, to look objects up in while it's being made:
    /// its tables, and each export's data as it is now. Unlike
    /// [`to_bytes`](PackageEditor::to_bytes), the data is laid out in no
    /// particular order, and the references aren't checked. Data kept from
    /// the last call is used again: a versioned export's
    /// ([`add_versioned`](PackageEditor::add_versioned)) when its version
    /// is the same, any other's when it's made the same again where it was.
    ///
    /// # Errors
    ///
    /// An export's data can't be made (the error says which).
    pub fn snapshot(&mut self, packages: &Packages) -> Result<Package> {
        // Taken while the data is made (and lost if that fails: it's only
        // a cache).
        let mut cache = std::mem::take(&mut self.snapshot);
        cache.at.resize(self.data.len(), None);
        // Compacted when it's mostly data no export uses any more. Only
        // versioned data can move; the rest is made again.
        let used: usize = cache.at.iter().flatten().map(|(_, _, size)| size).sum();
        if cache.len > 2 * used + SNAPSHOT_SLACK || cache.chunks.len() > SNAPSHOT_CHUNKS {
            let mut bytes = Vec::with_capacity(used);
            let mut at = std::mem::take(&mut cache.at);
            for entry in &mut at {
                *entry = entry.and_then(|(version, at, size)| {
                    let version = version?;
                    bytes.extend_from_slice(cache.get(&[], at, size));
                    Some((Some(version), bytes.len() - size, size))
                });
            }
            cache.at = at;
            cache.len = bytes.len();
            cache.chunks = vec![(0, Arc::new(bytes))];
        }
        // What's made this time, after the rest.
        let mut pending = Vec::new();
        let mut tables = self.tables.clone();
        let changed = self
            .changes
            .as_ref()
            .and_then(|changes| changes.take(self.data.len()));
        for (i, data) in self.data.iter().enumerate() {
            let kept = cache.at[i];
            // Unchanged since the last time, as it says.
            if let (Some(changed), Some((Some(was), at, size)), Data::Versioned(_, version)) =
                (&changed, kept, data)
                && !changed[i]
            {
                debug_assert_eq!(was, version(), "export {i} changed unmarked");
                let export = &mut tables.exports[i];
                export.serial_size = u32::try_from(size).expect("an export's data is under 4 GiB");
                export.serial_offset = (size != 0).then_some(at as u32);
                continue;
            }
            let make = |at: usize| match data {
                Data::Original(original) => packages
                    .resave(&self.package, *original, at)
                    .map(|(_, bytes)| bytes),
                Data::New(make) | Data::Versioned(make, _) => make(at),
            };
            let version = match data {
                Data::Versioned(_, version) => Some(version()),
                _ => None,
            };
            let reused = match (kept, version) {
                (Some((Some(was), at, size)), Some(now)) if was == now => Some((at, size)),
                // Made again where it was, and the same as it was.
                (Some((_, at, size)), None) => {
                    let bytes = make(at).map_err(|e| self.export_error(i, e))?;
                    (bytes == cache.get(&pending, at, size)).then_some((at, size))
                }
                _ => None,
            };
            let (at, size) = match reused {
                Some(found) => found,
                None => {
                    let at = cache.len + pending.len();
                    let bytes = make(at).map_err(|e| self.export_error(i, e))?;
                    pending.extend_from_slice(&bytes);
                    (at, bytes.len())
                }
            };
            cache.at[i] = Some((version, at, size));
            let export = &mut tables.exports[i];
            export.serial_size = u32::try_from(size).expect("an export's data is under 4 GiB");
            export.serial_offset = (size != 0).then_some(at as u32);
        }
        let mut summary = self.summary.clone();
        summary.name_count = tables.names.len() as u32;
        summary.import_count = tables.imports.len() as u32;
        summary.export_count = tables.exports.len() as u32;
        if !pending.is_empty() {
            cache.chunks.push((cache.len, Arc::new(pending)));
            cache.len = cache.chunks.last().map_or(0, |(base, b)| base + b.len());
        }
        let package = Package::from_parts(
            self.package.name.clone(),
            summary,
            tables,
            Arc::new(cache.chunks.clone()),
            cache.len,
        );
        self.snapshot = cache;
        Ok(package)
    }

    /// `error` making export `i`'s data, saying which export it is.
    fn export_error(&self, i: usize, error: Error) -> Error {
        let which = format!(
            "export {} ({})",
            ObjectRef::Export(i).raw(),
            self.name_of(self.tables.exports[i].object_name)
        );
        match error {
            Error::Unwritable(message) => Error::Unwritable(format!("{}: {}", which, message)),
            Error::InvalidData { offset, reason } => Error::InvalidData {
                offset,
                reason: format!("{}: {}", which, reason),
            },
            other => other,
        }
    }

    /// Sets the struct an export extends (`SuperField`, in the export table:
    /// a class's superclass, a function's overridden function, a struct's
    /// parent), which [`add`](PackageEditor::add) leaves as none. The
    /// struct's own data has it as well (`UField::SuperField`), and it's
    /// written there by its type, as the engine writes both.
    ///
    /// # Errors
    ///
    /// [`Error::Unwritable`] if `export` isn't an export of the package.
    /// What `super_struct` refers to is checked when the package is
    /// written.
    pub fn set_super_struct(&mut self, export: ObjectRef, super_struct: ObjectRef) -> Result<()> {
        let ObjectRef::Export(index) = export else {
            return Err(Error::Unwritable(format!(
                "only an export has a super struct, not object {}",
                export.raw()
            )));
        };
        let entry = self.tables.exports.get_mut(index).ok_or_else(|| {
            Error::Unwritable(format!("there's no export {} to extend a struct", index))
        })?;
        entry.super_struct = super_struct;
        Ok(())
    }

    /// Sets the flags of an export (a class that turns out to be native, as
    /// its declaration is read after the export is added).
    ///
    /// # Errors
    ///
    /// [`Error::Unwritable`] if `export` isn't an export of the package.
    pub fn set_flags(&mut self, export: ObjectRef, flags: ObjectFlags) -> Result<()> {
        let ObjectRef::Export(index) = export else {
            return Err(Error::Unwritable(format!(
                "only an export has flags, not object {}",
                export.raw()
            )));
        };
        let entry = self.tables.exports.get_mut(index).ok_or_else(|| {
            Error::Unwritable(format!("there's no export {index} to set the flags of"))
        })?;
        entry.flags = flags;
        Ok(())
    }

    /// Adds an export with no data (a package, or a group).
    pub fn add_empty(
        &mut self,
        class: ObjectRef,
        outer: ObjectRef,
        name: &str,
        flags: ObjectFlags,
    ) -> ObjectRef {
        self.push(
            class,
            outer,
            name,
            flags,
            Data::New(Box::new(|_| Ok(Vec::new()))),
        )
    }

    fn push(
        &mut self,
        class: ObjectRef,
        outer: ObjectRef,
        name: &str,
        flags: ObjectFlags,
        data: Data,
    ) -> ObjectRef {
        let object_name = self.name(name);
        self.tables.exports.push(Export {
            class,
            super_struct: ObjectRef::Null,
            outer,
            object_name,
            flags,
            serial_size: 0,
            serial_offset: None,
        });
        self.data.push(data);
        ObjectRef::Export(self.tables.exports.len() - 1)
    }

    /// The package as the bytes of a file, laid out as
    /// [`Package::to_bytes`] does: each export's data is written again, in
    /// export order, at the offset it gets (`packages` finds the classes
    /// their declarations are in, as for [`Packages::resave`]).
    ///
    /// The last generation in the summary gets the new counts, as
    /// `UObject::SavePackage` does. The GUID is the new one from
    /// [`PackageEditor::new`] (see [`PackageEditor::keep_guid`]).
    ///
    /// # Errors
    ///
    /// [`Error::Unwritable`] if the summary can't be written (see
    /// [`Summary::write`]), an export's data can't be written again (the
    /// error says which), or the tables are wrong: an object refers to
    /// another that isn't there.
    pub fn to_bytes(&self, packages: &Packages) -> Result<Vec<u8>> {
        let (version, licensee) = (self.summary.version(), self.summary.licensee_version());
        self.tables.check_references()?;
        let summary_size = self.summary.write()?.len();
        let names = self.tables.write_names(version, licensee);
        let imports = self.tables.write_imports(version, licensee);

        let mut tables = self.tables.clone();
        let mut body = Vec::new();
        let mut at = summary_size + names.len();
        for (i, (export, data)) in tables.exports.iter_mut().zip(&self.data).enumerate() {
            let bytes = match data {
                Data::Original(original) => packages
                    .resave(&self.package, *original, at)
                    .map(|(_, bytes)| bytes),
                Data::New(make) | Data::Versioned(make, _) => make(at),
            }
            .map_err(|error| self.export_error(i, error))?;
            export.serial_size =
                u32::try_from(bytes.len()).expect("an export's data is under 4 GiB");
            export.serial_offset = (!bytes.is_empty()).then_some(at as u32);
            at += bytes.len();
            body.push(bytes);
        }
        let import_offset = at;
        let export_offset = import_offset + imports.len();
        let exports = tables.write_exports(version, licensee);

        let mut summary = self.summary.clone();
        let offset = |value: usize| u32::try_from(value).expect("a package under 4 GiB");
        summary.name_count = tables.names.len() as u32;
        summary.name_offset = offset(summary_size);
        summary.import_count = tables.imports.len() as u32;
        summary.import_offset = offset(import_offset);
        summary.export_count = tables.exports.len() as u32;
        summary.export_offset = offset(export_offset);
        if let Some(last) = summary.generations.last_mut() {
            last.export_count = summary.export_count;
            last.name_count = summary.name_count;
        }

        let mut out = summary.write().expect("written above");
        out.extend_from_slice(&names);
        for bytes in body {
            out.extend_from_slice(&bytes);
        }
        out.extend_from_slice(&imports);
        out.extend_from_slice(&exports);
        Ok(out)
    }

    /// Puts the tables in another order: `names[i]`, `imports[i]` and
    /// `exports[i]` are the old indices of the new entry `i`, each a
    /// permutation. The tables' own references are changed to match; what the
    /// exports' data refers to isn't, which is for the data to do when it's
    /// made (see [`SaveHooks`](crate::archive::SaveHooks)) with
    /// [`Reorder::object`] and [`Reorder::name`].
    ///
    /// # Errors
    ///
    /// [`Error::Unwritable`] if an order isn't a permutation, or an export's
    /// data is the original package's, which can't be changed that way.
    pub fn reorder(&mut self, order: &Reorder) -> Result<()> {
        let (names, imports, exports) = (&order.names, &order.imports, &order.exports);
        let permutation = |new_to_old: &[usize], len: usize| {
            let mut seen = vec![false; len];
            new_to_old.len() == len
                && new_to_old
                    .iter()
                    .all(|&i| i < len && !std::mem::replace(&mut seen[i], true))
        };
        if !permutation(names, self.tables.names.len())
            || !permutation(imports, self.tables.imports.len())
            || !permutation(exports, self.tables.exports.len())
        {
            return Err(Error::Unwritable(
                "a table order isn't a permutation".into(),
            ));
        }
        if self.data.iter().any(|d| matches!(d, Data::Original(_))) {
            return Err(Error::Unwritable(
                "data of the original package can't be moved to another order".into(),
            ));
        }
        let name = |old: usize| order.name(NameRef(old as i32)).0 as usize;
        let object = |old: ObjectRef| order.object(old);
        let old = self.tables.clone();
        self.tables.names = names.iter().map(|&i| old.names[i].clone()).collect();
        self.names = NameIndex::of(&self.tables.names);
        self.tables.imports = imports
            .iter()
            .map(|&i| {
                let import = &old.imports[i];
                Import {
                    class_package: name(import.class_package),
                    class_name: name(import.class_name),
                    outer: object(import.outer),
                    object_name: name(import.object_name),
                }
            })
            .collect();
        self.tables.exports = exports
            .iter()
            .map(|&i| {
                let export = &old.exports[i];
                Export {
                    class: object(export.class),
                    super_struct: object(export.super_struct),
                    outer: object(export.outer),
                    object_name: name(export.object_name),
                    ..export.clone()
                }
            })
            .collect();
        let mut data: Vec<Option<Data>> = std::mem::take(&mut self.data)
            .into_iter()
            .map(Some)
            .collect();
        self.data = exports
            .iter()
            .map(|&i| data[i].take().expect("a permutation"))
            .collect();
        // Its data's places are by the old order.
        self.snapshot = SnapshotCache::default();
        Ok(())
    }

    /// Writes the package to `path`, compressed if its extension is `.uz2`
    /// (as the engine decides). It's written to a file beside it first and
    /// moved over `path` when that's done, so `path` is never left half
    /// written; if anything fails, `path` is as it was.
    ///
    /// # Errors
    ///
    /// As [`PackageEditor::to_bytes`], and [`Error::Io`] if the file can't
    /// be written.
    pub fn save(&self, packages: &Packages, path: &Path) -> Result<()> {
        let mut bytes = self.to_bytes(packages)?;
        if crate::edit::is_uz2(path) {
            bytes = uz2::compress(&bytes);
        }
        let mut temporary = path.as_os_str().to_owned();
        temporary.push(".usagi-tmp");
        let temporary = PathBuf::from(temporary);
        std::fs::write(&temporary, &bytes)
            .and_then(|_| std::fs::rename(&temporary, path))
            .inspect_err(|_| {
                let _ = std::fs::remove_file(&temporary);
            })?;
        Ok(())
    }

    /// Puts every object of package `source` in this one, as the engine's
    /// `LoadPackage` does when it loads a file into a package of another
    /// name (`#exec OBJ LOAD FILE=... PACKAGE=...`): each export becomes an
    /// export here, at the same path, and each import an import. A group
    /// that's here already is used, not made again. Returns the export here
    /// of each export of `source`, in order.
    ///
    /// Each object's data is written again by its type, with its names
    /// and objects changed to this package's: its tagged properties read by
    /// their declarations, which `packages` finds. `then` gives, each time
    /// the package is written, hooks to change the data's names and objects
    /// once more, after that (as for data whose package is reordered, see
    /// [`PackageEditor::reorder`]), or none.
    ///
    /// # Errors
    ///
    /// [`Error::Unwritable`], with nothing changed, if `source`'s version
    /// isn't this package's, an object that isn't a group is at a path that's
    /// taken here, an import refers to this package, or an export's data
    /// can't be written again this way (a class, an object with a state
    /// frame or a property declaration; data no type reads; a tag whose
    /// value is bytes that may hold names or objects), and
    /// [`Error::InvalidData`] if it doesn't read.
    pub fn merge(
        &mut self,
        source: Arc<Package>,
        packages: &Packages,
        then: impl Fn() -> Option<Arc<dyn SaveHooks>> + Send + Sync + 'static,
    ) -> Result<Vec<ObjectRef>> {
        let (version, licensee) = (self.summary.version(), self.summary.licensee_version());
        if (source.summary.version(), source.summary.licensee_version()) != (version, licensee) {
            return Err(Error::Unwritable(format!(
                "{} is version {} (licensee {}), not {version} (licensee {licensee})",
                source.name,
                source.summary.version(),
                source.summary.licensee_version()
            )));
        }
        let parts = (0..source.exports().len())
            .map(|export| packages.parts(&source, export))
            .collect::<Result<Vec<_>>>()?;
        // What each export is here: a group that's here already, or a new
        // export.
        let is_group =
            |class: Option<String>| class.is_some_and(|c| c.eq_ignore_ascii_case("Core.Package"));
        let mut existing: Vec<Option<usize>> = Vec::new();
        for i in 0..source.exports().len() {
            let path = source.path(ObjectRef::Export(i)).unwrap_or_default();
            let found = self.find_path(&path);
            if let Some(found) = found {
                let source_group = is_group(source.full_path(source.exports()[i].class));
                let here_group = is_group(self.import_path(self.tables.exports[found].class));
                if !(source_group && here_group) {
                    return Err(Error::Unwritable(format!(
                        "{path} is in {} already",
                        self.package.name
                    )));
                }
            }
            existing.push(found);
        }
        for i in 0..source.imports().len() {
            let mut root = i;
            while let ObjectRef::Import(outer) = source.imports()[root].outer {
                root = outer;
            }
            let package = &source.names()[source.imports()[root].object_name].name;
            if package.eq_ignore_ascii_case(&self.package.name) {
                return Err(Error::Unwritable(format!(
                    "{} refers to {}, the package it's merged into",
                    source.name,
                    source.path(ObjectRef::Import(i)).unwrap_or_default()
                )));
            }
        }

        // Nothing can fail from here on.
        let names: Vec<i32> = source
            .names()
            .iter()
            .map(|entry| self.name(&entry.name) as i32)
            .collect();
        let mut imports = vec![ObjectRef::Null; source.imports().len()];
        for i in 0..source.imports().len() {
            self.merge_import(&source, i, &mut imports);
        }
        // Where each export will be: an export's outer may come after it.
        let mut next = self.tables.exports.len();
        let exports: Vec<ObjectRef> = existing
            .iter()
            .map(|found| {
                ObjectRef::Export(found.unwrap_or_else(|| {
                    next += 1;
                    next - 1
                }))
            })
            .collect();
        let mut by_name = HashMap::new();
        for (i, entry) in source.names().iter().enumerate() {
            by_name.entry(entry.name.to_ascii_lowercase()).or_insert(i);
        }
        let map = Arc::new(MergeMap {
            names,
            by_name,
            imports,
            exports: exports.clone(),
        });
        let then: Arc<dyn Fn() -> Option<Arc<dyn SaveHooks>> + Send + Sync> = Arc::new(then);
        for (i, (found, parts)) in existing.iter().zip(parts).enumerate() {
            if found.is_some() {
                continue;
            }
            let export = &source.exports()[i];
            let name = self
                .name_of(names_index(&map, export.object_name))
                .to_string();
            let (writer, then, from) = (Arc::clone(&map), Arc::clone(&then), Arc::clone(&source));
            let made = self.push(
                map.object(export.class),
                map.object(export.outer),
                &name,
                export.flags,
                Data::New(Box::new(move |offset| {
                    Ok(writer.write(&from, i, &parts, then(), version, licensee, offset))
                })),
            );
            debug_assert_eq!(made, exports[i]);
            let last = self.tables.exports.len() - 1;
            self.tables.exports[last].super_struct = map.object(export.super_struct);
        }
        self.snapshot = SnapshotCache::default();
        Ok(exports)
    }

    /// Import `i` of `source` here, its outers first, noted in `imports`.
    fn merge_import(&mut self, source: &Package, i: usize, imports: &mut [ObjectRef]) -> ObjectRef {
        if imports[i] != ObjectRef::Null {
            return imports[i];
        }
        let import = &source.imports()[i];
        let outer = match import.outer {
            ObjectRef::Import(j) => self.merge_import(source, j, imports),
            _ => ObjectRef::Null,
        };
        let name = |n: usize| source.names()[n].name.to_string();
        let here = self.add_import(
            &name(import.class_package),
            &name(import.class_name),
            outer,
            &name(import.object_name),
        );
        imports[i] = here;
        here
    }

    /// The index of the export at `path` (`Group.Name`), if there is one.
    fn find_path(&self, path: &str) -> Option<usize> {
        let mut found = None;
        for part in path.split('.') {
            let outer = found.map_or(ObjectRef::Null, ObjectRef::Export);
            found = Some(self.find_index(outer, part)?);
        }
        found
    }

    /// The path of an import (`Core.Package`), or `None` for anything else.
    fn import_path(&self, mut object: ObjectRef) -> Option<String> {
        let mut parts = Vec::new();
        while let ObjectRef::Import(i) = object {
            parts.push(self.name_of(self.tables.imports[i].object_name));
            object = self.tables.imports[i].outer;
        }
        parts.reverse();
        (!parts.is_empty()).then(|| parts.join("."))
    }

    fn name_of(&self, name: usize) -> &str {
        &self.tables.names[name].name
    }
}

/// Where the names and objects of a package merged into another are there
/// (see [`PackageEditor::merge`]).
struct MergeMap {
    names: Vec<i32>,
    /// The source's names, by their lowercase spelling.
    by_name: HashMap<String, usize>,
    imports: Vec<ObjectRef>,
    exports: Vec<ObjectRef>,
}

/// Where name `name` of the merged package is here.
fn names_index(map: &MergeMap, name: usize) -> usize {
    map.names[name] as usize
}

impl SaveHooks for MergeMap {
    fn object(&self, object: ObjectRef) -> ObjectRef {
        match object {
            ObjectRef::Null => ObjectRef::Null,
            ObjectRef::Import(i) => self.imports[i],
            ObjectRef::Export(i) => self.exports[i],
        }
    }

    fn name(&self, name: NameRef) -> NameRef {
        NameRef(self.names[name.0 as usize])
    }
}

/// A [`MergeMap`], then hooks after it.
struct Then {
    map: Arc<MergeMap>,
    then: Option<Arc<dyn SaveHooks>>,
}

impl SaveHooks for Then {
    fn object(&self, object: ObjectRef) -> ObjectRef {
        let object = self.map.object(object);
        self.then
            .as_ref()
            .map_or(object, |then| then.object(object))
    }

    fn name(&self, name: NameRef) -> NameRef {
        let name = self.map.name(name);
        self.then.as_ref().map_or(name, |then| then.name(name))
    }
}

/// The names of tagged properties written into the package merged into:
/// a name's index there, through the hooks after the merge.
struct MergedNames<'a> {
    hooks: &'a Then,
}

impl crate::Names for MergedNames<'_> {
    fn index(&mut self, name: &str) -> Result<i32> {
        // A tag's names are the source's, which are all here.
        let index = self.hooks.map.by_name[&name.to_ascii_lowercase()];
        Ok(self.hooks.name(NameRef(index as i32)).0)
    }
}

impl MergeMap {
    /// The data of export `export` of `source`, read as `parts`, written as
    /// it is in the package merged into, at `offset`.
    #[allow(clippy::too_many_arguments)]
    fn write(
        self: &Arc<Self>,
        source: &Package,
        export: usize,
        parts: &Parts,
        then: Option<Arc<dyn SaveHooks>>,
        version: u16,
        licensee: u16,
        offset: usize,
    ) -> Vec<u8> {
        let hooks = Arc::new(Then {
            map: Arc::clone(self),
            then,
        });
        let mut names = MergedNames { hooks: &hooks };
        let at = Placement {
            version,
            licensee,
            offset,
        };
        write_parts(source, export, parts, hooks.clone(), &mut names, at)
    }
}

/// The versions of the package data is written for, and where it is in
/// the file.
#[derive(Clone, Copy)]
pub(crate) struct Placement {
    pub(crate) version: u16,
    pub(crate) licensee: u16,
    pub(crate) offset: usize,
}

/// The data of export `export` of `source`, read as `parts`, written with
/// its objects and names changed by `hooks` (and its tags' names looked up
/// in `names`), at `at`. `native`, if given, writes the native data in place
/// of its type.
pub(crate) fn write_parts(
    source: &Package,
    export: usize,
    parts: &Parts,
    hooks: Arc<dyn SaveHooks>,
    names: &mut dyn Names,
    at: Placement,
) -> Vec<u8> {
    write_parts_with(source, export, parts, hooks, names, at, None)
}

/// Writes native data at the end of [`write_parts_with`]'s saver.
pub(crate) type WriteNative<'a> = &'a dyn Fn(&mut Saver);

/// [`write_parts`], with the native data written by `native` if it's given.
pub(crate) fn write_parts_with(
    source: &Package,
    export: usize,
    parts: &Parts,
    hooks: Arc<dyn SaveHooks>,
    names: &mut dyn Names,
    at: Placement,
    native: Option<WriteNative>,
) -> Vec<u8> {
    if parts.empty {
        return Vec::new();
    }
    let mut data = match &parts.frame {
        Some(frame) => {
            let mut ar = Saver::new(at.version, at.licensee)
                .at(at.offset)
                .hooked(Some(Arc::clone(&hooks)));
            ar.put(frame.clone());
            ar.into_bytes()
        }
        None => Vec::new(),
    };
    let tags: Vec<crate::Property> = parts
        .tags
        .iter()
        .map(|tag| crate::Property {
            value: remap(&tag.value, hooks.as_ref()),
            ..tag.clone()
        })
        .collect();
    data.extend(
        write_properties(&tags, names)
            .expect("tags read from a package can be written, with its names"),
    );
    if let Some((write, start)) = parts.native {
        let mut ar = Saver::new(at.version, at.licensee).at(at.offset + data.len());
        match native {
            Some(native) => native(&mut ar),
            None => {
                ar = ar.hooked(Some(hooks));
                write(source, &mut ar, export, start)
                    .expect("native data read once already can be read again");
            }
        }
        data.extend(ar.into_bytes());
    }
    data
}

/// A tag's value with its objects changed by `hooks` (its names are
/// strings, which are looked up when it's written).
fn remap(value: &crate::Value, hooks: &dyn SaveHooks) -> crate::Value {
    use crate::Value;
    let tags = |properties: &[crate::Property]| -> Vec<crate::Property> {
        properties
            .iter()
            .map(|p| crate::Property {
                value: remap(&p.value, hooks),
                ..p.clone()
            })
            .collect()
    };
    match value {
        Value::Object(object) => Value::Object(hooks.object(*object)),
        Value::Delegate { object, function } => Value::Delegate {
            object: hooks.object(*object),
            function: function.clone(),
        },
        Value::Struct(properties) => Value::Struct(tags(properties)),
        Value::StructArray(elements) => {
            Value::StructArray(elements.iter().map(|e| tags(e)).collect())
        }
        Value::List(values) => Value::List(values.iter().map(|v| remap(v, hooks)).collect()),
        other => other.clone(),
    }
}
