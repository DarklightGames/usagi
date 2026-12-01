//! Properties' types and the layouts of classes and structs: what an
//! object's values are, wherever its class was declared (a package or
//! source).

use std::sync::Arc;

/// `CPF_ExportObject`: the object it refers to is exported with it.
pub const CPF_EXPORT_OBJECT: u32 = 0x0000_0008;
/// `CPF_Native`: the property isn't stored; C++ serializes it.
pub const CPF_NATIVE: u32 = 0x0000_1000;
/// `CPF_Transient`: the property isn't stored.
pub const CPF_TRANSIENT: u32 = 0x0000_2000;
/// `CPF_Config`: the property is loaded from the class's `.ini` file.
pub const CPF_CONFIG: u32 = 0x0000_4000;
/// `CPF_Localized`: the property is loaded from the package's `.int` file.
pub const CPF_LOCALIZED: u32 = 0x0000_8000;
/// `CPF_GlobalConfig`: like `CPF_Config`, from the declaring class's section.
pub const CPF_GLOBAL_CONFIG: u32 = 0x0004_0000;
/// `CPF_NoExport`: the property isn't exported.
pub const CPF_NO_EXPORT: u32 = 0x0080_0000;
/// `CPF_Cache`: DumpInt exports the property even when it's the same as the
/// superclass's, in some classes (see [`localization`](crate::localization)).
pub const CPF_CACHE: u32 = 0x0100_0000;

/// An enum: its values' names, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Enum {
    pub name: String,
    pub values: Vec<String>,
}

impl Enum {
    /// The value named `name` (in any case).
    pub fn value(&self, name: &str) -> Option<u8> {
        self.values
            .iter()
            .position(|value| value.eq_ignore_ascii_case(name))
            .and_then(|i| u8::try_from(i).ok())
    }
}

/// A property's type.
#[derive(Debug, Clone, PartialEq)]
pub enum Type {
    /// A byte, and its enum if it's one.
    Byte(Option<Arc<Enum>>),
    Int,
    Bool,
    Float,
    /// An object or a class.
    Object,
    Name,
    Str,
    Delegate,
    Pointer,
    /// A map, which the engine never stores and treats as always equal.
    Map,
    /// A dynamic array.
    Array(Box<Type>),
    Struct(Arc<Layout>),
    /// A type whose declaration couldn't be read: its values are unknown.
    Unknown,
}

impl Type {
    /// Whether it's a struct with a localized member, or an array of them.
    /// An array's inner property is localized when the array is
    /// (`CPF_PropagateToArrayInner`), so only its struct matters.
    pub fn has_localized(&self) -> bool {
        match self {
            Type::Struct(layout) => layout.properties().iter().any(Property::is_localized),
            Type::Array(inner) => inner.has_localized(),
            _ => false,
        }
    }
}

/// A property of a class or struct.
#[derive(Debug, Clone, PartialEq)]
pub struct Property {
    pub name: String,
    /// The number of elements of a static array; 1 otherwise.
    pub array_dim: usize,
    /// `CPF_` flags.
    pub flags: u32,
    /// Whether it's in an editor category (`var()`), which exports it even
    /// if it's native or transient.
    pub has_category: bool,
    pub ty: Type,
}

impl Property {
    /// Whether the engine stores its value (`UProperty::ShouldSerializeValue`):
    /// it isn't native or transient.
    pub fn is_stored(&self) -> bool {
        self.flags & (CPF_NATIVE | CPF_TRANSIENT) == 0
    }

    /// Whether it's exported as text (`UProperty::Port`).
    pub fn is_ported(&self) -> bool {
        (self.has_category || self.flags & (CPF_NATIVE | CPF_TRANSIENT) == 0)
            && !self.name.eq_ignore_ascii_case("Class")
            && self.flags & CPF_NO_EXPORT == 0
    }

    /// Whether it's localized (`UProperty::IsLocalized`): it's
    /// `CPF_Localized`, or it's a struct with a localized member, or an
    /// array of them (`UStructProperty::IsLocalized`,
    /// `UArrayProperty::IsLocalized`).
    pub fn is_localized(&self) -> bool {
        self.flags & CPF_LOCALIZED != 0 || self.ty.has_localized()
    }

    /// The name defaults and T3D give it: a delegate's property
    /// (`__OnClick__Delegate`) by its delegate's name (`OnClick`).
    pub fn text_name(&self) -> &str {
        if self.ty == Type::Delegate {
            let trimmed = self.name.trim_start_matches('_');
            if let Some(end) = trimmed.find('_') {
                return &trimmed[..end];
            }
        }
        &self.name
    }
}

/// The properties of a class or struct, inherited ones included, in the
/// order the engine goes through them (`TFieldIterator`: a struct's own,
/// then its superclass's). Each element of each property is a *slot* of an
/// object's values.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    name: String,
    properties: Vec<Property>,
    /// The first slot of each property.
    starts: Vec<usize>,
    slots: usize,
}

impl Layout {
    pub fn new(name: impl Into<String>, properties: Vec<Property>) -> Layout {
        let mut starts = Vec::with_capacity(properties.len());
        let mut slots = 0;
        for property in &properties {
            starts.push(slots);
            slots += property.array_dim;
        }
        Layout {
            name: name.into(),
            properties,
            starts,
            slots,
        }
    }

    /// The class's or struct's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn properties(&self) -> &[Property] {
        &self.properties
    }

    /// The property named `name` (in any case), the nearest if more than
    /// one has the name.
    pub fn find(&self, name: &str) -> Option<usize> {
        self.properties
            .iter()
            .position(|property| property.name.eq_ignore_ascii_case(name))
    }

    /// The slot of element `index` of property `property`.
    pub fn slot(&self, property: usize, index: usize) -> Option<usize> {
        let start = *self.starts.get(property)?;
        (index < self.properties[property].array_dim).then_some(start + index)
    }

    /// The property of `parent`, the layout of this one's superclass, that
    /// property `property` is: the same declaration, inherited. `None` for
    /// a property this class or struct declares itself, which may have the
    /// name of one it inherits (`ParticleEmitter`'s `Name`).
    ///
    /// A layout ends with its superclass's properties, so they're matched
    /// by their place from the end, as the engine matches them by their
    /// offsets, and checked by name.
    pub fn inherited(&self, parent: &Layout, property: usize) -> Option<usize> {
        let own = self.properties.len().checked_sub(parent.properties.len())?;
        let p = property.checked_sub(own)?;
        let same = self
            .properties
            .get(property)?
            .name
            .eq_ignore_ascii_case(&parent.properties[p].name);
        same.then_some(p)
    }

    /// The number of slots: every element of every property.
    pub fn slots(&self) -> usize {
        self.slots
    }
}
