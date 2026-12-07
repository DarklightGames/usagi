//! Values from tags alone, for tags no declaration reads (their class can't
//! be found, no class declares them, or the engine skips them because
//! their type isn't their declaration's): each property's type is worked
//! out from its tags' values, so they can be shown as the declared ones
//! are. They're what's stored, not what the engine has.

use std::sync::Arc;

use usagi_pkg::{ObjectRef, Package, Property as Tag, PropertyType, Reading, Value as TagValue};

use crate::compiled::object_path;
use crate::{Layout, Property, Type, Value, Values};

/// The values of `tags`, in a layout of their own named `name`: a property
/// for each name, in the order they first come, with as many elements as
/// its highest array index needs. An element whose tags disagree on its
/// type is unknown, as is an element no tag sets.
pub fn tag_values(name: &str, package: &Package, tags: &[Tag]) -> Values {
    let typed: Vec<_> = tags
        .iter()
        .map(|tag| (tag, typed(package, &tag.value)))
        .collect();
    let mut properties: Vec<Property> = Vec::new();
    for (tag, (ty, _)) in &typed {
        let dim = tag.array_index as usize + 1;
        match properties
            .iter_mut()
            .find(|p| p.name.eq_ignore_ascii_case(&tag.name))
        {
            Some(property) => property.array_dim = property.array_dim.max(dim),
            None => properties.push(Property::new(&tag.name, dim, 0, ty.clone())),
        }
    }
    let layout = Arc::new(Layout::new(name, properties));
    let mut values = Values::zero(Arc::clone(&layout));
    for i in 0..layout.properties().len() {
        for index in 0..layout.properties()[i].array_dim {
            values.set(i, index, Value::Unknown);
        }
    }
    for (tag, (ty, value)) in typed {
        let i = layout.find(&tag.name).expect("added above");
        let value = if layout.properties()[i].ty == ty {
            value
        } else {
            Value::Unknown
        };
        values.set(i, tag.array_index as usize, value);
    }
    values
}

/// A tag's value and the type it's taken to have.
fn typed(package: &Package, value: &TagValue) -> (Type, Value) {
    let object = |object: ObjectRef| object_path(package, object);
    match value {
        TagValue::Byte(b) => (Type::Byte(None), Value::Byte(*b)),
        TagValue::Int(i) => (Type::Int, Value::Int(*i)),
        TagValue::Bool(b) => (Type::Bool, Value::Bool(*b)),
        TagValue::Float(f) => (Type::Float, Value::Float(*f)),
        TagValue::Object(o) => (
            Type::Object {
                class: None,
                meta_class: None,
            },
            Value::Object(object(*o)),
        ),
        TagValue::Name(name) => (Type::Name, Value::Name(name.clone())),
        TagValue::Str(text) => (Type::Str, Value::Str(text.clone())),
        TagValue::Delegate {
            object: o,
            function,
        } => (
            Type::Delegate,
            Value::Delegate {
                object: object(*o),
                function: function.clone(),
            },
        ),
        TagValue::Vector { x, y, z } => fixed(
            "Vector",
            &[
                ("X", Value::Float(*x)),
                ("Y", Value::Float(*y)),
                ("Z", Value::Float(*z)),
            ],
        ),
        TagValue::Rotator { pitch, yaw, roll } => fixed(
            "Rotator",
            &[
                ("Pitch", Value::Int(*pitch)),
                ("Yaw", Value::Int(*yaw)),
                ("Roll", Value::Int(*roll)),
            ],
        ),
        TagValue::Color { r, g, b, a } => fixed(
            "Color",
            &[
                ("B", Value::Byte(*b)),
                ("G", Value::Byte(*g)),
                ("R", Value::Byte(*r)),
                ("A", Value::Byte(*a)),
            ],
        ),
        TagValue::Struct(members) => {
            let values = tag_values("", package, members);
            (
                Type::Struct(Arc::clone(values.layout())),
                Value::Struct(values.into_slots()),
            )
        }
        // One layout for every element: each one's members, in the order
        // they first come.
        TagValue::StructArray(elements) => {
            let all: Vec<Tag> = elements.iter().flatten().cloned().collect();
            let layout = Arc::clone(tag_values("", package, &all).layout());
            let elements = elements
                .iter()
                .map(|members| {
                    let values = tag_values("", package, members);
                    Value::Struct(within(&layout, &values))
                })
                .collect();
            (
                Type::Array(Box::new(Type::Struct(layout))),
                Value::Array(elements),
            )
        }
        TagValue::List(elements) => {
            let typed: Vec<_> = elements.iter().map(|e| typed(package, e)).collect();
            let inner = typed
                .first()
                .map(|(ty, _)| ty.clone())
                .unwrap_or(Type::Unknown);
            let elements = typed
                .into_iter()
                .map(|(ty, value)| if ty == inner { value } else { Value::Unknown })
                .collect();
            (Type::Array(Box::new(inner)), Value::Array(elements))
        }
        // An array of bytes, or of elements of a size that can't be told.
        TagValue::Array { len, data } if *len == data.len() => (
            Type::Array(Box::new(Type::Byte(None))),
            Value::Array(data.iter().map(|b| Value::Byte(*b)).collect()),
        ),
        TagValue::Array { .. } | TagValue::Raw(_) => (Type::Unknown, Value::Unknown),
    }
}

/// A struct's members, from another layout's values, by name: unknown
/// where they don't have it, or have it as another type.
fn within(layout: &Arc<Layout>, values: &Values) -> Vec<Value> {
    let mut slots = Values::zero(Arc::clone(layout));
    for (i, property) in layout.properties().iter().enumerate() {
        let theirs = values.layout().find(&property.name);
        for index in 0..property.array_dim {
            let value = theirs
                .filter(|&j| values.layout().properties()[j].ty == property.ty)
                .and_then(|j| values.get(j, index))
                .cloned()
                .unwrap_or(Value::Unknown);
            slots.set(i, index, value);
        }
    }
    slots.into_slots()
}

/// One of the structs stored in binary, with its members.
fn fixed(name: &str, members: &[(&str, Value)]) -> (Type, Value) {
    let properties = members
        .iter()
        .map(|(member, value)| {
            let ty = match value {
                Value::Float(_) => Type::Float,
                Value::Int(_) => Type::Int,
                _ => Type::Byte(None),
            };
            Property::new(*member, 1, 0, ty)
        })
        .collect();
    let layout = Arc::new(Layout::new(name, properties));
    let slots = members.iter().map(|(_, value)| value.clone()).collect();
    (Type::Struct(layout), Value::Struct(slots))
}

/// Why values can't be written as tags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagError(pub String);

impl std::fmt::Display for TagError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TagError {}

/// The tags an object of `values` is saved with, the inverse of
/// [`tag_values`]: a tag for each element that differs from `parent` (the
/// class's defaults), in the layout's order, as
/// `UStruct::SerializeTaggedProperties` saves them (see
/// [`Values::changes`]).
///
/// It writes bytes, integers, floats, bools, names and strings, and the
/// structs the engine stores in binary (`Vector`, `Rotator` and `Color`).
///
/// # Errors
///
/// [`TagError`] for a changed element it doesn't write (an object, an array,
/// another struct), one whose difference isn't known, or a struct whose
/// members aren't the ones of its name.
pub fn changed_tags(values: &Values, parent: &Values) -> Result<Vec<Tag>, TagError> {
    let mut tags = Vec::new();
    for change in values.changes(Some(parent)) {
        let property = &values.layout().properties()[change.property];
        let unsupported = |what: &str| {
            TagError(format!(
                "{}'s {} isn't written as a tag",
                property.name, what
            ))
        };
        if !change.known {
            return Err(unsupported("value, which has changed, or may have"));
        }
        let value = values
            .get(change.property, change.index)
            .expect("a change is of an element");
        let (kind, struct_name, value) = match (&property.ty, value) {
            (Type::Byte(_), Value::Byte(b)) => (PropertyType::Byte, None, TagValue::Byte(*b)),
            (Type::Int, Value::Int(i)) => (PropertyType::Int, None, TagValue::Int(*i)),
            (Type::Bool, Value::Bool(b)) => (PropertyType::Bool, None, TagValue::Bool(*b)),
            (Type::Float, Value::Float(f)) => (PropertyType::Float, None, TagValue::Float(*f)),
            (Type::Name, Value::Name(n)) => (PropertyType::Name, None, TagValue::Name(n.clone())),
            (Type::Str, Value::Str(s)) => (PropertyType::Str, None, TagValue::Str(s.clone())),
            (Type::Struct(layout), Value::Struct(slots)) => {
                let member = |name: &str| {
                    layout
                        .find(name)
                        .and_then(|i| layout.slot(i, 0))
                        .and_then(|slot| slots.get(slot))
                };
                let byte = |name| match member(name) {
                    Some(Value::Byte(b)) => Ok(*b),
                    _ => Err(unsupported("struct, which has no such member")),
                };
                let float = |name| match member(name) {
                    Some(Value::Float(f)) => Ok(*f),
                    _ => Err(unsupported("struct, which has no such member")),
                };
                let int = |name| match member(name) {
                    Some(Value::Int(i)) => Ok(*i),
                    _ => Err(unsupported("struct, which has no such member")),
                };
                let value = match layout.name().to_ascii_lowercase().as_str() {
                    "color" => TagValue::Color {
                        r: byte("R")?,
                        g: byte("G")?,
                        b: byte("B")?,
                        a: byte("A")?,
                    },
                    "vector" => TagValue::Vector {
                        x: float("X")?,
                        y: float("Y")?,
                        z: float("Z")?,
                    },
                    "rotator" => TagValue::Rotator {
                        pitch: int("Pitch")?,
                        yaw: int("Yaw")?,
                        roll: int("Roll")?,
                    },
                    _ => return Err(unsupported("struct")),
                };
                (PropertyType::Struct, Some(layout.name().to_string()), value)
            }
            (Type::Object { .. }, _) => return Err(unsupported("object")),
            (Type::Array(_), _) => return Err(unsupported("array")),
            _ => return Err(unsupported("type")),
        };
        tags.push(Tag {
            name: property.name.clone(),
            kind,
            struct_name,
            array_index: change.index as u32,
            offset: 0,
            value_offset: 0,
            size: 0,
            tag_size: 0,
            value,
            reading: Reading::Declared,
        });
    }
    Ok(tags)
}
