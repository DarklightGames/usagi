//! Values, and an object's values: a value for each slot of its class's
//! layout.

use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use crate::types::{Layout, Type};

/// An object, by its class and path (`Package.Group.Name`). Two references
/// are to the same object if their paths are equal in any case: an object
/// has one path, wherever it's referred to from.
#[derive(Debug, Clone)]
pub struct ObjectPath {
    /// The name of the object's class, without its package.
    pub class: String,
    pub path: String,
}

impl ObjectPath {
    pub fn new(class: impl Into<String>, path: impl Into<String>) -> ObjectPath {
        ObjectPath {
            class: class.into(),
            path: path.into(),
        }
    }

    /// The object's own name: the last part of its path.
    pub fn name(&self) -> &str {
        self.path.rsplit('.').next().unwrap_or_default()
    }
}

impl PartialEq for ObjectPath {
    fn eq(&self, other: &Self) -> bool {
        self.path.eq_ignore_ascii_case(&other.path)
    }
}

impl Eq for ObjectPath {}

impl Hash for ObjectPath {
    fn hash<H: Hasher>(&self, state: &mut H) {
        for byte in self.path.bytes() {
            state.write_u8(byte.to_ascii_lowercase());
        }
    }
}

impl fmt::Display for ObjectPath {
    /// `Class'Package.Group.Name'`, as T3D and UnrealScript write it.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}'{}'", self.class, self.path)
    }
}

/// A value of one of a [`Type`]'s.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Byte(u8),
    /// An `int`, or a pointer.
    Int(i32),
    Bool(bool),
    Float(f32),
    Name(String),
    Str(String),
    /// An object or a class; `None` for none.
    Object(Option<ObjectPath>),
    Delegate {
        object: Option<ObjectPath>,
        function: String,
    },
    /// A struct's values: one for each slot of its layout.
    Struct(Vec<Value>),
    /// A dynamic array's elements.
    Array(Vec<Value>),
    /// A value that couldn't be worked out: a declaration or a value that
    /// couldn't be read. Nothing is known to be equal to it, or different.
    Unknown,
}

impl Value {
    /// The value of a type that has all its bytes zero, as the engine
    /// starts every property (`appMemzero`): `0`, `False`, `None`, `""`, an
    /// empty array, a struct of zeros.
    pub fn zero(ty: &Type) -> Value {
        match ty {
            Type::Byte(_) => Value::Byte(0),
            Type::Int | Type::Pointer => Value::Int(0),
            Type::Bool => Value::Bool(false),
            Type::Float => Value::Float(0.0),
            Type::Object { .. } => Value::Object(None),
            Type::Name => Value::Name("None".to_string()),
            Type::Str => Value::Str(String::new()),
            Type::Delegate => Value::Delegate {
                object: None,
                function: "None".to_string(),
            },
            Type::Array(_) => Value::Array(Vec::new()),
            Type::Struct(layout) => Value::Struct(zeros(layout)),
            Type::Map | Type::Unknown => Value::Unknown,
        }
    }

    /// A struct's values, one for each slot of its layout; `None` for any
    /// other value.
    pub fn members(&self) -> Option<&[Value]> {
        match self {
            Value::Struct(members) => Some(members),
            _ => None,
        }
    }
}

/// A zero for each slot of a layout.
fn zeros(layout: &Layout) -> Vec<Value> {
    let mut slots = Vec::with_capacity(layout.slots());
    for property in layout.properties() {
        let zero = Value::zero(&property.ty);
        slots.extend(std::iter::repeat_n(zero, property.array_dim));
    }
    slots
}

/// Whether two values of type `ty` are the same, as the engine compares
/// them (`UProperty::Identical`); `None` if that can't be known, because
/// one has an unknown value or isn't of the type.
///
/// Floats compare as numbers (`0.0` is `-0.0`), strings with case, names
/// without, objects by path, arrays element by element, and structs slot by
/// slot, every slot, stored or not. Maps are always the same.
pub fn identical(ty: &Type, a: &Value, b: &Value) -> Option<bool> {
    match (ty, a, b) {
        (Type::Map, _, _) => Some(true),
        (Type::Byte(_), Value::Byte(a), Value::Byte(b)) => Some(a == b),
        (Type::Int | Type::Pointer, Value::Int(a), Value::Int(b)) => Some(a == b),
        (Type::Bool, Value::Bool(a), Value::Bool(b)) => Some(a == b),
        (Type::Float, Value::Float(a), Value::Float(b)) => Some(a == b),
        (Type::Name, Value::Name(a), Value::Name(b)) => Some(a.eq_ignore_ascii_case(b)),
        (Type::Str, Value::Str(a), Value::Str(b)) => Some(a == b),
        (Type::Object { .. }, Value::Object(a), Value::Object(b)) => Some(a == b),
        (
            Type::Delegate,
            Value::Delegate {
                object: a,
                function: f,
            },
            Value::Delegate {
                object: b,
                function: g,
            },
        ) => Some(a == b && f.eq_ignore_ascii_case(g)),
        (Type::Array(inner), Value::Array(a), Value::Array(b)) => {
            if a.len() != b.len() {
                return Some(false);
            }
            all(a.iter().zip(b).map(|(a, b)| identical(inner, a, b)))
        }
        (Type::Struct(layout), Value::Struct(a), Value::Struct(b)) => {
            if a.len() != layout.slots() || b.len() != layout.slots() {
                return None;
            }
            let mut results = Vec::with_capacity(a.len());
            for (i, property) in layout.properties().iter().enumerate() {
                for index in 0..property.array_dim {
                    let slot = layout.slot(i, index).expect("in the layout");
                    results.push(identical(&property.ty, &a[slot], &b[slot]));
                }
            }
            all(results.into_iter())
        }
        _ => None,
    }
}

/// Three-valued "and": false if any is false, else unknown if any is.
fn all(results: impl Iterator<Item = Option<bool>>) -> Option<bool> {
    let mut known = true;
    for result in results {
        match result {
            Some(false) => return Some(false),
            None => known = false,
            Some(true) => {}
        }
    }
    known.then_some(true)
}

/// An object's values (a class's defaults, or an instance's): a value for
/// each slot of its layout.
#[derive(Debug, Clone, PartialEq)]
pub struct Values {
    layout: Arc<Layout>,
    slots: Vec<Value>,
}

impl Values {
    /// Every slot zero, as an object of a class with no superclass starts.
    pub fn zero(layout: Arc<Layout>) -> Values {
        let slots = zeros(&layout);
        Values { layout, slots }
    }

    /// A subclass's values before its own defaults are applied: the
    /// superclass's values of the properties it declares, and zero for the
    /// subclass's own (`UObject::InitProperties`, which copies the
    /// superclass's defaults).
    pub fn inherit(layout: Arc<Layout>, parent: &Values) -> Values {
        // Each slot made once: the parent's value, or else zero.
        let mut slots = Vec::with_capacity(layout.slots());
        for (i, property) in layout.properties().iter().enumerate() {
            let from = layout.inherited(&parent.layout, i);
            for index in 0..property.array_dim {
                slots.push(
                    from.and_then(|p| parent.get(p, index))
                        .cloned()
                        .unwrap_or_else(|| Value::zero(&property.ty)),
                );
            }
        }
        Values { layout, slots }
    }

    pub fn layout(&self) -> &Arc<Layout> {
        &self.layout
    }

    /// The values of every slot, in the layout's order: a struct's value
    /// ([`Value::Struct`]).
    pub fn into_slots(self) -> Vec<Value> {
        self.slots
    }

    /// The value of element `index` of property `property`.
    pub fn get(&self, property: usize, index: usize) -> Option<&Value> {
        self.layout
            .slot(property, index)
            .map(|slot| &self.slots[slot])
    }

    /// The value of element `index` of the property named `name`.
    pub fn find(&self, name: &str, index: usize) -> Option<&Value> {
        self.get(self.layout.find(name)?, index)
    }

    /// The value `parent` (its superclass's values) has for element `index`
    /// of property `property`, if the property is inherited from it (see
    /// [`Layout::inherited`]).
    pub fn inherited<'p>(
        &self,
        parent: &'p Values,
        property: usize,
        index: usize,
    ) -> Option<&'p Value> {
        parent.get(self.layout.inherited(&parent.layout, property)?, index)
    }

    /// The value of element `index` of property `property`, to change.
    pub fn get_mut(&mut self, property: usize, index: usize) -> Option<&mut Value> {
        self.layout
            .slot(property, index)
            .map(|slot| &mut self.slots[slot])
    }

    /// Sets element `index` of property `property`; false if there's no
    /// such element.
    pub fn set(&mut self, property: usize, index: usize, value: Value) -> bool {
        match self.get_mut(property, index) {
            Some(slot) => {
                *slot = value;
                true
            }
            None => false,
        }
    }

    /// The elements whose values differ from `parent`'s, as the engine
    /// saves a class's defaults (`UStruct::SerializeTaggedProperties`): every
    /// element of every stored property, compared with the same element of
    /// the parent if it has the property, and with zero otherwise (or if
    /// there's no parent). An element whose difference is unknown is
    /// included, marked.
    pub fn changes(&self, parent: Option<&Values>) -> Vec<Change> {
        let mut changes = Vec::new();
        for (i, property) in self.layout.properties().iter().enumerate() {
            if !property.is_stored() {
                continue;
            }
            for index in 0..property.array_dim {
                let value = self.get(i, index).expect("in the layout");
                let zero;
                let base = match parent.and_then(|parent| self.inherited(parent, i, index)) {
                    Some(base) => base,
                    None => {
                        zero = Value::zero(&property.ty);
                        &zero
                    }
                };
                match identical(&property.ty, value, base) {
                    Some(true) => {}
                    same => changes.push(Change {
                        property: i,
                        index,
                        known: same.is_some(),
                    }),
                }
            }
        }
        changes
    }
}

/// An element of an object's values that differs from its parent's: see
/// [`Values::changes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Change {
    pub property: usize,
    pub index: usize,
    /// False if whether it differs is unknown.
    pub known: bool,
}
