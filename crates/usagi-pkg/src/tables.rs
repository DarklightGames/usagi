//! The name, import and export tables. See `ULinkerLoad::ULinkerLoad`,
//! `operator<<(FArchive&, FObjectImport&)` and
//! `operator<<(FArchive&, FObjectExport&)` in the engine's
//! `Core/Src/UnLinker.cpp`, and `operator<<(FArchive&, FNameEntry&)` in
//! `Core/Src/UnName.cpp`.

use crate::archive::{FString, Saver};
use crate::reader::Reader;
use crate::{Error, ObjectFlags, Result, Summary};

/// The first version whose names are `FString`s. Older names are
/// null-terminated.
const STRING_NAMES_VERSION: u16 = 64;

/// The longest name the engine keeps (`NAME_SIZE - 1`); longer ones are
/// cut short.
const MAX_NAME_LEN: usize = 63;

/// A reference to an object: none, an export or an import. On disk it's an
/// `i32`: 0, export `n - 1` for `n > 0`, or import `-n - 1` for `n < 0`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum ObjectRef {
    #[default]
    Null,
    /// An index into [`Package::exports`](crate::Package::exports).
    Export(usize),
    /// An index into [`Package::imports`](crate::Package::imports).
    Import(usize),
}

impl ObjectRef {
    /// The reference stored on disk as `raw`.
    pub fn from_raw(raw: i32) -> ObjectRef {
        match raw {
            0 => ObjectRef::Null,
            n if n > 0 => ObjectRef::Export(n as usize - 1),
            n => ObjectRef::Import((n + 1).unsigned_abs() as usize),
        }
    }

    /// The reference as it's stored on disk: exports are numbered 1, 2,
    /// 3, ... and imports -1, -2, -3, ...
    pub fn raw(self) -> i32 {
        match self {
            ObjectRef::Null => 0,
            ObjectRef::Export(i) => i as i32 + 1,
            ObjectRef::Import(i) => -(i as i32) - 1,
        }
    }
}

/// An entry of the name table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameEntry {
    pub name: std::sync::Arc<str>,
    /// Object flags (`RF_*`); the engine only loads a name whose flags have
    /// one of the `LoadFor*` bits of the current context.
    pub flags: u32,
}

/// An object in another package that this one refers to (`FObjectImport`).
/// Names are indices into [`Package::names`](crate::Package::names).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Import {
    /// The package that defines the object's class.
    pub class_package: usize,
    pub class_name: usize,
    /// The import's outer: another import, or [`ObjectRef::Null`] for a
    /// top-level package.
    pub outer: ObjectRef,
    pub object_name: usize,
}

/// An object in this package (`FObjectExport`). Names are indices into
/// [`Package::names`](crate::Package::names).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Export {
    /// The object's class; [`ObjectRef::Null`] if the object is itself a
    /// class (its class is `Core.Class`).
    pub class: ObjectRef,
    /// For classes, structs, states and functions, the struct they extend
    /// (`SuperField`); otherwise [`ObjectRef::Null`].
    pub super_struct: ObjectRef,
    /// The export's outer; [`ObjectRef::Null`] for the package itself.
    pub outer: ObjectRef,
    pub object_name: usize,
    pub flags: ObjectFlags,
    /// The size of the object's data.
    pub serial_size: u32,
    /// Where the object's data is; `None` if it has none.
    pub serial_offset: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tables {
    pub names: Vec<NameEntry>,
    pub imports: Vec<Import>,
    pub exports: Vec<Export>,
}

/// Reads and checks the tables of the package `bytes`, whose summary is
/// `summary`.
pub fn read(bytes: &[u8], summary: &Summary) -> Result<Tables> {
    read_parts(Reader::new(bytes), Reader::new(bytes), bytes.len(), summary)
}

/// The tables, from the parts of a file of `size` bytes with the names
/// (`names`) and with the import and export tables (`r`).
pub(crate) fn read_parts(
    mut names: Reader,
    mut r: Reader,
    size: usize,
    summary: &Summary,
) -> Result<Tables> {
    names.seek(summary.name_offset as usize);
    let names = read_names(&mut names, summary)?;
    let name_count = names.len();
    let name = |r: &mut Reader, object: &dyn Fn() -> String, field: &str| {
        let index = r.index("import or export table")?;
        usize::try_from(index)
            .ok()
            .filter(|&i| i < name_count)
            .ok_or_else(|| {
                invalid(format!(
                    "{}: the {} is name {}, but there are {} names",
                    object(),
                    field,
                    index,
                    name_count
                ))
            })
    };

    r.seek(summary.import_offset as usize);
    let mut imports = Vec::new();
    for i in 0..summary.import_count as usize {
        let object = || describe(ObjectRef::Import(i));
        imports.push(Import {
            class_package: name(&mut r, &object, "class package")?,
            class_name: name(&mut r, &object, "class name")?,
            outer: ObjectRef::from_raw(r.i32("import table")?),
            object_name: name(&mut r, &object, "object name")?,
        });
    }

    r.seek(summary.export_offset as usize);
    let mut exports = Vec::new();
    for i in 0..summary.export_count as usize {
        let object = || describe(ObjectRef::Export(i));
        let class = ObjectRef::from_raw(r.index("export table")?);
        let super_struct = ObjectRef::from_raw(r.index("export table")?);
        let outer = ObjectRef::from_raw(r.i32("export table")?);
        let object_name = name(&mut r, &object, "object name")?;
        let flags = ObjectFlags(r.u32("export table")?);
        let serial_size = r.index("export table")?;
        let serial_offset = if serial_size != 0 {
            Some(r.index("export table")?)
        } else {
            None
        };
        let serial_size = u32::try_from(serial_size)
            .map_err(|_| invalid(format!("{}: its size is {}", object(), serial_size)))?;
        let serial_offset = serial_offset
            .map(|offset| {
                u32::try_from(offset)
                    .ok()
                    .filter(|&o| u64::from(o) + u64::from(serial_size) <= size as u64)
                    .ok_or_else(|| {
                        invalid(format!(
                            "{}: its data ({} bytes at offset {}) isn't in the file ({} bytes)",
                            object(),
                            serial_size,
                            offset,
                            size
                        ))
                    })
            })
            .transpose()?;
        exports.push(Export {
            class,
            super_struct,
            outer,
            object_name,
            flags,
            serial_size,
            serial_offset,
        });
    }

    let tables = Tables {
        names,
        imports,
        exports,
    };
    tables.check_references()?;
    Ok(tables)
}

/// The name table, read from where `r` is.
fn read_names(r: &mut Reader, summary: &Summary) -> Result<Vec<NameEntry>> {
    let mut names = Vec::new();
    for _ in 0..summary.name_count {
        let name = if summary.version() >= STRING_NAMES_VERSION {
            r.string("name table")?
        } else {
            r.c_string("name table")?
        };
        names.push(NameEntry {
            name: name.chars().take(MAX_NAME_LEN).collect::<String>().into(),
            flags: r.u32("name table")?,
        });
    }
    Ok(names)
}

/// How many bytes the name table takes, if `bytes` (the file from the
/// start of the table) holds all of it.
pub(crate) fn names_size(bytes: &[u8], summary: &Summary) -> Option<usize> {
    let mut r = Reader::new(bytes);
    read_names(&mut r, summary).ok()?;
    Some(r.pos())
}

/// A name as the engine writes it: Latin-1 if every character fits, UTF-16
/// if not, with the terminating null counted. An empty name is a count of 0
/// with nothing after it.
fn name_string(name: &str) -> FString {
    if name.is_empty() {
        FString::Latin1(Vec::new())
    } else if name.chars().all(|c| u32::from(c) <= 0xFF) {
        let mut bytes: Vec<u8> = name.chars().map(|c| c as u8).collect();
        bytes.push(0);
        FString::Latin1(bytes)
    } else {
        let mut units: Vec<u16> = name.encode_utf16().collect();
        units.push(0);
        FString::Utf16(units)
    }
}

impl Tables {
    /// The name table as bytes, as `operator<<(FArchive&, FNameEntry&)`
    /// writes it. Only for versions that have string names, which
    /// [`Package::to_bytes`](crate::Package::to_bytes) makes sure of.
    pub(crate) fn write_names(&self, version: u16, licensee_version: u16) -> Vec<u8> {
        let mut ar = Saver::new(version, licensee_version);
        for entry in &self.names {
            ar.put(name_string(&entry.name));
            ar.put_u32(entry.flags);
        }
        ar.into_bytes()
    }

    /// The import table as bytes (`operator<<(FArchive&, FObjectImport&)`).
    pub(crate) fn write_imports(&self, version: u16, licensee_version: u16) -> Vec<u8> {
        let mut ar = Saver::new(version, licensee_version);
        for import in &self.imports {
            ar.put_index(name_index(import.class_package));
            ar.put_index(name_index(import.class_name));
            ar.put_i32(import.outer.raw());
            ar.put_index(name_index(import.object_name));
        }
        ar.into_bytes()
    }

    /// The export table as bytes (`operator<<(FArchive&, FObjectExport&)`),
    /// with each export's `serial_size` and `serial_offset` as they are.
    pub(crate) fn write_exports(&self, version: u16, licensee_version: u16) -> Vec<u8> {
        let mut ar = Saver::new(version, licensee_version);
        for export in &self.exports {
            ar.put_index(export.class.raw());
            ar.put_index(export.super_struct.raw());
            ar.put_i32(export.outer.raw());
            ar.put_index(name_index(export.object_name));
            ar.put_u32(export.flags.0);
            // Sizes and offsets were compact indices, so they fit.
            ar.put_index(export.serial_size as i32);
            if let Some(offset) = export.serial_offset {
                ar.put_index(offset as i32);
            }
        }
        ar.into_bytes()
    }

    /// Checks that every object reference is in range, that imports are
    /// only inside imports (the engine asserts it), and that no object is
    /// inside itself.
    pub(crate) fn check_references(&self) -> Result<()> {
        for (i, import) in self.imports.iter().enumerate() {
            let object = ObjectRef::Import(i);
            if let ObjectRef::Export(_) = import.outer {
                return Err(invalid(format!(
                    "{}: its outer is export {}; an import must be in an import",
                    describe(object),
                    import.outer.raw()
                )));
            }
            self.check_reference(object, "outer", import.outer)?;
        }
        for (i, export) in self.exports.iter().enumerate() {
            let object = ObjectRef::Export(i);
            self.check_reference(object, "class", export.class)?;
            self.check_reference(object, "super", export.super_struct)?;
            self.check_reference(object, "outer", export.outer)?;
        }
        // Now that every outer is in range, look for loops.
        let objects = self.imports.len() + self.exports.len();
        let starts = (0..self.imports.len())
            .map(ObjectRef::Import)
            .chain((0..self.exports.len()).map(ObjectRef::Export));
        for start in starts {
            let mut current = start;
            for _ in 0..=objects {
                current = self.outer(current);
                if current == ObjectRef::Null {
                    break;
                }
            }
            if current != ObjectRef::Null {
                return Err(invalid(format!(
                    "{}: its outers form a loop",
                    describe(start)
                )));
            }
        }
        Ok(())
    }

    fn check_reference(&self, object: ObjectRef, field: &str, target: ObjectRef) -> Result<()> {
        let in_range = match target {
            ObjectRef::Null => true,
            ObjectRef::Export(i) => i < self.exports.len(),
            ObjectRef::Import(i) => i < self.imports.len(),
        };
        if in_range {
            return Ok(());
        }
        Err(invalid(format!(
            "{}: its {} is object {}, but there are {} imports and {} exports",
            describe(object),
            field,
            target.raw(),
            self.imports.len(),
            self.exports.len()
        )))
    }

    /// The outer of an object; `Null` for `Null`.
    pub fn outer(&self, object: ObjectRef) -> ObjectRef {
        match object {
            ObjectRef::Null => ObjectRef::Null,
            ObjectRef::Export(i) => self.exports[i].outer,
            ObjectRef::Import(i) => self.imports[i].outer,
        }
    }
}

/// "import -3" or "export 5".
fn describe(object: ObjectRef) -> String {
    match object {
        ObjectRef::Import(_) => format!("import {}", object.raw()),
        _ => format!("export {}", object.raw()),
    }
}

/// A name's index as it's stored. Names were read as compact indices, so
/// they fit.
fn name_index(name: usize) -> i32 {
    name as i32
}

fn invalid(message: String) -> Error {
    Error::InvalidTable(message)
}
