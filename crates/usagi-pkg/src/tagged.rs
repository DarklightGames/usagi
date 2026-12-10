//! Writing tagged properties, as `UStruct::SerializeTaggedProperties` and
//! `FPropertyTag` save them (`Core/Src/UnClass.cpp`).
//!
//! [`write_properties`] writes a list of [`Property`]s as they were read (or
//! made): each one's tag, then its value, and the `None` that ends the list.
//! It writes what it's given, in the order given; it doesn't leave out
//! values equal to their class's defaults, as the engine does, which doesn't
//! change how the engine loads them.

use crate::archive::{FString, Saver, Serialize, compact_index};
use crate::{Error, ObjectRef, Package, Property, PropertyType, Result, Value};

/// Where a name's index comes from when properties are written: a package's
/// name table, or one that names are added to.
pub trait Names {
    /// The index of `name` in the name table.
    ///
    /// # Errors
    ///
    /// [`Error::Unwritable`] if it has no index and can't be given one.
    fn index(&mut self, name: &str) -> Result<i32>;
}

/// The names of a package as it is: a name that isn't in it is an error.
impl Names for &Package {
    fn index(&mut self, name: &str) -> Result<i32> {
        let names = self.names();
        // Names are case-insensitive; the table's spelling wins.
        let found = names
            .iter()
            .position(|entry| &*entry.name == name)
            .or_else(|| {
                names
                    .iter()
                    .position(|entry| entry.name.eq_ignore_ascii_case(name))
            });
        found
            .map(|index| index as i32)
            .ok_or_else(|| unwritable(format!("the name {:?} isn't in the package's names", name)))
    }
}

/// Writes properties, then the `None` that ends them.
///
/// Each tag's size is worked out as the engine does, including its quirk with
/// structs: the size in a struct's tag counts the objects and names inside it
/// as one byte each, so it's short by a byte for each property whose size
/// then needs a size byte of its own (see the file format document). The
/// engine ignores a struct's size when it loads one, and writing the same
/// gives the same bytes.
///
/// # Errors
///
/// [`Error::Unwritable`] if a property's value isn't one its type has, or a
/// name can't be found (see [`Names`]).
pub fn write_properties(properties: &[Property], names: &mut dyn Names) -> Result<Vec<u8>> {
    let mut writer = Writer { names, error: None };
    let bytes = writer.tags(properties, 0);
    match writer.error {
        Some(error) => Err(error),
        None => Ok(bytes),
    }
}

/// How wide the engine's counting archives find an object or a name: the real
/// archive's index in the first, and one byte in the ones inside it, whose
/// `MapObject` and `MapName` return 0. `level` is how deep the archive
/// being written to is: 0 for the real one, 1 for the one that counts a
/// property's value, 2 for the one that counts a property inside a struct.
fn is_counted(level: usize) -> bool {
    level > 1
}

/// Writes properties. A problem is kept, the first, and what's written after
/// it is nonsense that's thrown away: so writing is one pass with no
/// error to carry up.
struct Writer<'n> {
    names: &'n mut dyn Names,
    error: Option<Error>,
}

impl Writer<'_> {
    /// An index to a name, as an archive at `level` writes it.
    fn name(&mut self, name: &str, level: usize) -> Vec<u8> {
        if is_counted(level) {
            return vec![0];
        }
        match self.names.index(name) {
            Ok(index) => compact_index(index),
            Err(error) => {
                self.fail(error);
                vec![0]
            }
        }
    }

    /// Keeps the first problem.
    fn fail(&mut self, error: Error) {
        self.error.get_or_insert(error);
    }

    fn object(object: ObjectRef, level: usize) -> Vec<u8> {
        if is_counted(level) {
            vec![0]
        } else {
            compact_index(object.raw())
        }
    }

    /// A list of tagged properties and the `None` after them, written to an
    /// archive at `level`.
    fn tags(&mut self, properties: &[Property], level: usize) -> Vec<u8> {
        let mut out = Vec::new();
        for property in properties {
            out.extend(self.tag(property, level));
        }
        out.extend(self.name("None", level));
        out
    }

    /// A property's tag and value, written to an archive at `level`.
    fn tag(&mut self, property: &Property, level: usize) -> Vec<u8> {
        let value = self.property_value(property, level);
        // The tag's size is what the archive that counts it, one level
        // down, finds.
        // (Once inside the counting archives, one level counts as the next
        // does.)
        let size = if is_counted(level) {
            value.len()
        } else {
            self.property_value(property, level + 1).len()
        };
        let bool_set = property.kind == PropertyType::Bool && property.value == Value::Bool(true);

        let mut info = property.kind.id();
        info |= match size {
            1 => 0x00,
            2 => 0x10,
            4 => 0x20,
            12 => 0x30,
            16 => 0x40,
            0..=255 => 0x50,
            256..=65535 => 0x60,
            _ => 0x70,
        };
        if property.array_index != 0 || bool_set {
            info |= 0x80;
        }

        let mut out = self.name(&property.name, level);
        out.push(info);
        if property.kind == PropertyType::Struct {
            match property.struct_name.as_deref() {
                Some(name) => out.extend(self.name(name, level)),
                None => self.fail(unwritable(format!(
                    "the struct {} has no struct name",
                    property.name
                ))),
            }
        }
        match info & 0x70 {
            0x50 => out.push(size as u8),
            0x60 => out.extend((size as u16).to_le_bytes()),
            0x70 => out.extend((size as i32).to_le_bytes()),
            _ => {}
        }
        if info & 0x80 != 0 && property.kind != PropertyType::Bool {
            let index = property.array_index;
            match index {
                0..=127 => out.push(index as u8),
                128..=16383 => out.extend([(index >> 8) as u8 + 0x80, index as u8]),
                _ => out.extend([
                    (index >> 24) as u8 + 0xC0,
                    (index >> 16) as u8,
                    (index >> 8) as u8,
                    index as u8,
                ]),
            }
        }
        out.extend(value);
        out
    }

    /// A property's value as its tag has it: a bool's is in the tag.
    fn property_value(&mut self, property: &Property, level: usize) -> Vec<u8> {
        if property.kind == PropertyType::Bool {
            if !matches!(property.value, Value::Bool(_)) {
                self.fail(mismatch(property));
            }
            return Vec::new();
        }
        self.value(property, property.kind, &property.value, level)
    }

    /// A value, written to an archive at `level`. `property` is the property
    /// it belongs to, for its type.
    fn value(
        &mut self,
        property: &Property,
        kind: PropertyType,
        value: &Value,
        level: usize,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        match (kind, value) {
            (_, Value::Raw(bytes)) => out.extend(bytes),
            (PropertyType::Byte, Value::Byte(b)) => out.push(*b),
            (PropertyType::Int, Value::Int(i)) => out.extend(i.to_le_bytes()),
            (PropertyType::Float, Value::Float(f)) => out.extend(f.to_bits().to_le_bytes()),
            (PropertyType::Object | PropertyType::Class, Value::Object(object)) => {
                out.extend(Self::object(*object, level))
            }
            (PropertyType::Name, Value::Name(name)) => out.extend(self.name(name, level)),
            (PropertyType::Str, Value::Str(text)) => out.extend(string(text)),
            (PropertyType::Delegate, Value::Delegate { object, function }) => {
                out.extend(Self::object(*object, level));
                out.extend(self.name(function, level));
            }
            (PropertyType::Struct | PropertyType::Vector, Value::Vector { x, y, z }) => {
                for part in [x, y, z] {
                    out.extend(part.to_bits().to_le_bytes());
                }
            }
            (PropertyType::Struct | PropertyType::Rotator, Value::Rotator { pitch, yaw, roll }) => {
                for part in [pitch, yaw, roll] {
                    out.extend(part.to_le_bytes());
                }
            }
            (PropertyType::Struct, Value::Color { r, g, b, a }) => out.extend([*b, *g, *r, *a]),
            (PropertyType::Struct, Value::Struct(properties)) => {
                out.extend(self.tags(properties, level))
            }
            (PropertyType::Array, Value::StructArray(elements)) => {
                out.extend(compact_index(elements.len() as i32));
                for element in elements {
                    out.extend(self.tags(element, level));
                }
            }
            (PropertyType::Array, Value::Array { len, data }) => {
                out.extend(compact_index(*len as i32));
                out.extend(data);
            }
            (PropertyType::Array | PropertyType::FixedArray, Value::List(elements)) => {
                if kind == PropertyType::Array {
                    out.extend(compact_index(elements.len() as i32));
                }
                for element in elements {
                    out.extend(self.element(property, element, level));
                }
            }
            _ => self.fail(mismatch(property)),
        }
        out
    }

    /// An element of an array, or a field of a struct stored in binary: a
    /// bool is a byte, and anything else as it is on its own.
    fn element(&mut self, property: &Property, value: &Value, level: usize) -> Vec<u8> {
        let kind = match value {
            Value::Byte(_) => PropertyType::Byte,
            Value::Int(_) => PropertyType::Int,
            Value::Float(_) => PropertyType::Float,
            Value::Object(_) => PropertyType::Object,
            Value::Name(_) => PropertyType::Name,
            Value::Str(_) => PropertyType::Str,
            Value::Delegate { .. } => PropertyType::Delegate,
            Value::Bool(b) => return vec![u8::from(*b)],
            Value::List(_) => PropertyType::FixedArray,
            Value::Array { .. } | Value::StructArray(_) => PropertyType::Array,
            _ => PropertyType::Struct,
        };
        self.value(property, kind, value, level)
    }
}

/// A string as the engine writes it: Latin-1 if every character fits, UTF-16
/// if not, with the null counted; an empty string is a count of 0.
fn string(text: &str) -> Vec<u8> {
    let mut saver = Saver::new(128, 29);
    let mut fstring = if text.is_empty() {
        FString::Latin1(Vec::new())
    } else if text.chars().all(|c| u32::from(c) <= 0xFF) {
        let mut bytes: Vec<u8> = text.chars().map(|c| c as u8).collect();
        bytes.push(0);
        FString::Latin1(bytes)
    } else {
        let mut units: Vec<u16> = text.encode_utf16().collect();
        units.push(0);
        FString::Utf16(units)
    };
    fstring
        .serialize(&mut saver)
        .expect("a saver has nowhere to run out of");
    saver.into_bytes()
}

fn mismatch(property: &Property) -> Error {
    unwritable(format!(
        "the property {} is a {}, which its value, {:?}, isn't",
        property.name,
        property.kind.name(),
        property.value
    ))
}

fn unwritable(message: String) -> Error {
    Error::Unwritable(message)
}
