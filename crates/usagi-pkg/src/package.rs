use std::fmt;
use std::fs::File;
use std::path::Path;
use std::sync::Arc;

use memmap2::Mmap;

use crate::tables::{self, Tables};
use crate::{Error, Export, Import, NameEntry, ObjectRef, Result, Summary, uz2};

/// A package file: its summary, its name, import and export tables, and its
/// exports' data.
///
/// The tables are checked when the package is read: every name and object
/// reference is in range, no object is inside itself, and every export's
/// data is inside the file. So the methods that look things up can't fail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    /// The package's name, which the engine takes from the file name (see
    /// [`package_name`]). It names this package's exports: their paths in
    /// the file don't include it. Empty for a package read from bytes, until
    /// it's set.
    pub name: String,
    pub summary: Summary,
    /// The size of the package in bytes (once decompressed, for a `.uz2`).
    pub size: usize,
    /// The size of the `.uz2` file, if the package was compressed.
    pub compressed_size: Option<usize>,
    tables: Tables,
    bytes: Bytes,
}

/// The bytes of the whole file: in memory, the file mapped into it, or
/// read from the file the first time they're needed. Printed by `Debug` as
/// their length only.
#[derive(Clone)]
enum Bytes {
    Owned(Vec<u8>),
    Mapped(Arc<Mmap>),
    Lazy(Arc<LazyFile>),
    /// Pieces of the file, each with its offset, in order: an export's data
    /// is all in one ([`PackageEditor::snapshot`](crate::PackageEditor::snapshot)).
    Chunks(Arc<Vec<Chunk>>),
}

/// A piece of a file's bytes, and where it starts in the file.
pub(crate) type Chunk = (usize, Arc<Vec<u8>>);

impl Bytes {
    /// `size` bytes at `at`.
    fn slice(&self, at: usize, size: usize) -> &[u8] {
        match self {
            Bytes::Owned(bytes) => &bytes[at..][..size],
            Bytes::Mapped(map) => &map[at..][..size],
            Bytes::Lazy(file) => &file.bytes()[at..][..size],
            Bytes::Chunks(chunks) => {
                let i = chunks.partition_point(|(base, _)| *base <= at) - 1;
                let (base, bytes) = &chunks[i];
                &bytes[at - base..][..size]
            }
        }
    }

    /// All of them, copied if they're in pieces.
    fn whole(&self) -> std::borrow::Cow<'_, [u8]> {
        match self {
            Bytes::Owned(bytes) => bytes.as_slice().into(),
            Bytes::Mapped(map) => map[..].into(),
            Bytes::Lazy(file) => file.bytes().into(),
            Bytes::Chunks(chunks) => chunks
                .iter()
                .flat_map(|(_, bytes)| bytes.iter().copied())
                .collect::<Vec<u8>>()
                .into(),
        }
    }
}

/// A package file whose tables have been read, read whole when its data is
/// first needed ([`Package::open`]).
struct LazyFile {
    path: std::path::PathBuf,
    /// The file's size and modification time when its tables were read.
    size: u64,
    modified: Option<std::time::SystemTime>,
    bytes: std::sync::OnceLock<Vec<u8>>,
}

impl LazyFile {
    fn bytes(&self) -> &[u8] {
        self.bytes.get_or_init(|| {
            let read = std::fs::read(&self.path).ok().filter(|bytes| {
                bytes.len() as u64 == self.size && modified(&self.path) == self.modified
            });
            read.unwrap_or_else(|| {
                panic!(
                    "{} changed or went away after its tables were read",
                    self.path.display()
                )
            })
        })
    }
}

/// A file's modification time, if it has one.
fn modified(path: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// How much of a file [`Package::open`] reads first for the summary, and
/// then for the name table, doubling it until the table fits.
const OPEN_CHUNK: usize = 4096;

impl PartialEq for Bytes {
    fn eq(&self, other: &Self) -> bool {
        self.whole() == other.whole()
    }
}

impl Eq for Bytes {}

impl fmt::Debug for Bytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<{} bytes>", self.whole().len())
    }
}

/// A package's name, as the engine takes it from the file name: the part
/// before the first `.` (so `Engine` for `Engine.u` and `Engine.u.uz2`).
pub fn package_name(path: &Path) -> String {
    let file_name = path.file_name().unwrap_or_default().to_string_lossy();
    file_name.split('.').next().unwrap_or_default().to_string()
}

impl Package {
    /// Reads a package file into memory. A file whose extension is `.uz2`
    /// (in any case) is decompressed first: like the engine, it's the
    /// extension that says whether a file is compressed.
    ///
    /// The package keeps its own copy of the file, so the file can be
    /// changed, replaced or deleted afterwards, by this program or another.
    /// For reading many large packages quickly, see [`Package::map`].
    pub fn read(path: &Path) -> Result<Package> {
        let package = if crate::edit::is_uz2(path) {
            Package::from_uz2_bytes(&std::fs::read(path)?)?
        } else {
            Package::parse(Bytes::Owned(std::fs::read(path)?))?
        };
        Ok(Package::named(package, path))
    }

    /// Reads a package file's summary and tables, and the rest of it (the
    /// exports' data) only when [`export_data`](Package::export_data) is
    /// first called, so that the objects of a large package can be looked
    /// up without reading it all. A `.uz2` file is read whole, as
    /// [`Package::read`] reads it, and so is a file whose summary or name
    /// table doesn't fit where they are expected to.
    ///
    /// # Panics
    ///
    /// When the data is read, if the file's size or modification time has
    /// changed since its tables were read, or it can't be read.
    pub fn open(path: &Path) -> Result<Package> {
        if crate::edit::is_uz2(path) {
            return Package::read(path);
        }
        match Package::open_tables(path)? {
            Some(package) => Ok(Package::named(package, path)),
            None => Package::read(path),
        }
    }

    /// The package of a file, from its summary and tables alone: `None` if
    /// they aren't where they can be read from on their own.
    fn open_tables(path: &Path) -> Result<Option<Package>> {
        use std::io::{Read, Seek, SeekFrom};
        let modified = modified(path);
        let mut file = File::open(path)?;
        let size = file.metadata()?.len();
        let len = usize::try_from(size).expect("a package fits in memory");
        let read_at = |file: &mut File, at: usize, count: usize| -> std::io::Result<Vec<u8>> {
            let count = count.min(len.saturating_sub(at));
            let mut bytes = vec![0; count];
            file.seek(SeekFrom::Start(at as u64))?;
            file.read_exact(&mut bytes)?;
            Ok(bytes)
        };
        let head = read_at(&mut file, 0, OPEN_CHUNK)?;
        let Ok(summary) = Summary::read(&head) else {
            return Ok(None);
        };
        // The name table, as far as it goes.
        let name_offset = summary.name_offset as usize;
        if name_offset > len {
            return Ok(None);
        }
        let mut chunk = OPEN_CHUNK;
        let names = loop {
            let names = read_at(&mut file, name_offset, chunk)?;
            if tables::names_size(&names, &summary).is_some() {
                break names;
            }
            if name_offset + chunk >= len {
                return Ok(None);
            }
            chunk *= 2;
        };
        // The import and export tables, to the end of the file.
        let tables_at = (summary.import_offset.min(summary.export_offset) as usize).min(len);
        let rest = read_at(&mut file, tables_at, len)?;
        // The file's size, with nothing but those parts in it.
        let mut bytes = vec![0; len];
        bytes[..head.len()].copy_from_slice(&head);
        bytes[name_offset..][..names.len()].copy_from_slice(&names);
        bytes[tables_at..].copy_from_slice(&rest);
        let tables = tables::read(&bytes, &summary)?;
        Ok(Some(Package {
            name: String::new(),
            summary,
            size: len,
            compressed_size: None,
            tables,
            bytes: Bytes::Lazy(Arc::new(LazyFile {
                path: path.to_path_buf(),
                size,
                modified,
                bytes: std::sync::OnceLock::new(),
            })),
        }))
    }

    /// Reads a package file by mapping it into memory, rather than copying
    /// it: only the parts that are used are loaded, from the system's file
    /// cache, so many large packages can be open at once. A `.uz2` file is
    /// decompressed into memory, as [`Package::read`] does.
    ///
    /// Use it for short, read-only work on files nothing else is writing,
    /// such as exporting. The mapping lasts as long as the package or any
    /// clone of it, and while it does, on Windows the file can't be
    /// replaced, truncated or (usually) deleted, by this program or another.
    ///
    /// # Safety
    ///
    /// The file must not be changed while the mapping lasts, by this
    /// program or another. On Linux, nothing stops that: the package's data
    /// would change under it (which Rust's guarantees don't allow), and if
    /// the file is truncated, reading the part that's gone kills the
    /// program (`SIGBUS`). An I/O error while reading the mapped file (a
    /// network drive that goes away) is a crash too, not an error.
    pub unsafe fn map(path: &Path) -> Result<Package> {
        if crate::edit::is_uz2(path) {
            return Package::read(path);
        }
        // SAFETY: passed on to the caller. (An empty file maps to an empty
        // slice.)
        let map = File::open(path).and_then(|file| unsafe { Mmap::map(&file) })?;
        let package = Package::parse(Bytes::Mapped(Arc::new(map)))?;
        Ok(Package::named(package, path))
    }

    /// The package with its name taken from its file's.
    fn named(package: Package, path: &Path) -> Package {
        Package {
            name: package_name(path),
            ..package
        }
    }

    /// Reads a package from the bytes of the whole file.
    pub fn from_bytes(bytes: &[u8]) -> Result<Package> {
        Package::parse(Bytes::Owned(bytes.to_vec()))
    }

    /// Reads a package from the bytes of a whole `.uz2` file.
    pub fn from_uz2_bytes(bytes: &[u8]) -> Result<Package> {
        let package = Package::parse(Bytes::Owned(uz2::decompress(bytes)?))?;
        Ok(Package {
            compressed_size: Some(bytes.len()),
            ..package
        })
    }

    /// A package of `tables` whose exports' data is in `bytes` where the
    /// export table says, without the summary or the tables being in them
    /// (see [`PackageEditor::snapshot`](crate::PackageEditor::snapshot)).
    pub(crate) fn from_parts(
        name: String,
        summary: Summary,
        tables: Tables,
        chunks: Arc<Vec<Chunk>>,
        size: usize,
    ) -> Package {
        Package {
            name,
            summary,
            size,
            compressed_size: None,
            tables,
            bytes: Bytes::Chunks(chunks),
        }
    }

    fn parse(bytes: Bytes) -> Result<Package> {
        let (summary, tables, size) = {
            let whole = bytes.whole();
            let summary = Summary::read(&whole)?;
            let tables = tables::read(&whole, &summary)?;
            (summary, tables, whole.len())
        };
        Ok(Package {
            name: String::new(),
            summary,
            size,
            compressed_size: None,
            tables,
            bytes,
        })
    }

    /// The package as the bytes of a file, laid out as `UObject::SavePackage`
    /// does: the summary, the names, each export's data in export order, the
    /// imports and then the exports (see `docs/PACKAGE_FORMAT.md`). The
    /// summary's counts and offsets are worked out from the tables, and its
    /// GUID, generations and flags are kept.
    ///
    /// Export data is copied as it is, and some of it has absolute file
    /// offsets in it (`LazyArray`), so data may not move.
    ///
    /// # Errors
    ///
    /// [`Error::Unwritable`] if an export's data would be at a different
    /// offset than it is now, which means this package wasn't laid out
    /// this way to begin with (or its tables changed), or if the summary
    /// can't be written (see [`Summary::write`]).
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let (version, licensee) = (self.summary.version(), self.summary.licensee_version());
        // Before 68, the summary can't be written, and before 64, names
        // aren't strings; the summary's error comes first.
        let summary_size = self.summary.write()?.len();
        let names = self.tables.write_names(version, licensee);
        let imports = self.tables.write_imports(version, licensee);

        let mut summary = self.summary.clone();
        let mut at = summary_size + names.len();
        let mut exports = self.tables.clone();
        let mut data = Vec::new();
        for (i, export) in exports.exports.iter_mut().enumerate() {
            if export.serial_offset.is_none() {
                continue;
            }
            if export.serial_offset != u32::try_from(at).ok() {
                return Err(Error::Unwritable(format!(
                    "export {}'s data would move from offset {} to {}, which breaks the absolute offsets inside it",
                    ObjectRef::Export(i).raw(),
                    export.serial_offset.expect("checked"),
                    at
                )));
            }
            data.push(self.export_data(i));
            at += export.serial_size as usize;
        }
        let import_offset = at;
        let export_offset = import_offset + imports.len();
        let exports = exports.write_exports(version, licensee);

        let offset = |value: usize| u32::try_from(value).expect("a package under 4 GiB");
        summary.name_count = self.tables.names.len() as u32;
        summary.name_offset = offset(summary_size);
        summary.import_count = self.tables.imports.len() as u32;
        summary.import_offset = offset(import_offset);
        summary.export_count = self.tables.exports.len() as u32;
        summary.export_offset = offset(export_offset);

        let mut out = summary.write().expect("written above");
        out.extend_from_slice(&names);
        for data in data {
            out.extend_from_slice(data);
        }
        out.extend_from_slice(&imports);
        out.extend_from_slice(&exports);
        Ok(out)
    }

    /// The tables, for [`PackageEditor`](crate::PackageEditor).
    pub(crate) fn tables(&self) -> &Tables {
        &self.tables
    }

    /// The name table.
    pub fn names(&self) -> &[NameEntry] {
        &self.tables.names
    }

    /// The import table. Import `i` is [`ObjectRef::Import(i)`], stored on
    /// disk as `-i - 1`.
    pub fn imports(&self) -> &[Import] {
        &self.tables.imports
    }

    /// The export table. Export `i` is [`ObjectRef::Export(i)`], stored on
    /// disk as `i + 1`.
    pub fn exports(&self) -> &[Export] {
        &self.tables.exports
    }

    /// An export's data: `SerialSize` bytes at `SerialOffset`. Empty if it
    /// has none.
    ///
    /// # Panics
    ///
    /// If `export` is out of range.
    pub fn export_data(&self, export: usize) -> &[u8] {
        let export = &self.tables.exports[export];
        match export.serial_offset {
            Some(offset) => self
                .bytes
                .slice(offset as usize, export.serial_size as usize),
            None => &[],
        }
    }

    /// The name with this index. Every name index in an [`Import`] or
    /// [`Export`] of this package is valid.
    ///
    /// # Panics
    ///
    /// If `index` is out of range.
    pub fn name(&self, index: usize) -> &str {
        &self.tables.names[index].name
    }

    /// An object's name; `None` for [`ObjectRef::Null`].
    pub fn object_name(&self, object: ObjectRef) -> Option<&str> {
        let index = match object {
            ObjectRef::Null => return None,
            ObjectRef::Export(i) => self.tables.exports[i].object_name,
            ObjectRef::Import(i) => self.tables.imports[i].object_name,
        };
        Some(self.name(index))
    }

    /// An object's path: its outers' names and its own, outermost first,
    /// joined with `.`; `None` for [`ObjectRef::Null`].
    ///
    /// An import's path starts with the package it's in. An export's path
    /// doesn't include this package's own name, which isn't stored in the
    /// file (the engine takes it from the file name).
    pub fn path(&self, object: ObjectRef) -> Option<String> {
        let mut parts = Vec::new();
        let mut current = object;
        while let Some(name) = self.object_name(current) {
            parts.push(name);
            current = self.outer(current);
        }
        if parts.is_empty() {
            return None;
        }
        parts.reverse();
        Some(parts.join("."))
    }

    /// An object's outer: the object it's inside. [`ObjectRef::Null`] for a
    /// top-level import (a package), an export directly in this package, or
    /// [`ObjectRef::Null`] itself.
    pub fn outer(&self, object: ObjectRef) -> ObjectRef {
        self.tables.outer(object)
    }

    /// The outermost object an object is in: for an import, the package
    /// it comes from (a top-level `Core.Package` import, which is a file);
    /// for an export directly in this package, the export itself. The object
    /// itself if it has no outer; [`ObjectRef::Null`] for
    /// [`ObjectRef::Null`].
    pub fn top_level(&self, object: ObjectRef) -> ObjectRef {
        let mut current = object;
        loop {
            match self.outer(current) {
                ObjectRef::Null => return current,
                outer => current = outer,
            }
        }
    }

    /// The name of an export's class: `Class` if the export is itself a
    /// class (`ClassIndex` is 0).
    pub fn class_name(&self, export: &Export) -> &str {
        self.object_name(export.class).unwrap_or("Class")
    }

    /// The name of an object's class: an export's (see
    /// [`class_name`](Package::class_name)) or an import's; `None` for
    /// [`ObjectRef::Null`].
    pub fn object_class_name(&self, object: ObjectRef) -> Option<&str> {
        match object {
            ObjectRef::Null => None,
            ObjectRef::Export(i) => Some(self.class_name(&self.tables.exports[i])),
            ObjectRef::Import(i) => Some(self.name(self.tables.imports[i].class_name)),
        }
    }

    /// An object's path with its package: for an export, this package's
    /// [`name`](Package::name) and its [`path`](Package::path)
    /// (`MyPkg.Walls.Brick`); for an import, its path. `None` for
    /// [`ObjectRef::Null`].
    pub fn full_path(&self, object: ObjectRef) -> Option<String> {
        let path = self.path(object)?;
        Some(match object {
            ObjectRef::Export(_) => format!("{}.{}", self.name, path),
            _ => path,
        })
    }

    /// An object as UnrealScript and T3D refer to it: its class name and
    /// its [`full_path`](Package::full_path), as in
    /// `Texture'MyPkg.Walls.Brick'`; `None` (the T3D text for no object) for
    /// [`ObjectRef::Null`].
    pub fn reference(&self, object: ObjectRef) -> String {
        match (self.object_class_name(object), self.full_path(object)) {
            (Some(class), Some(path)) => format!("{}'{}'", class, path),
            _ => "None".to_string(),
        }
    }
}
