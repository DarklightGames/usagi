//! Properties' types and the layouts of classes and structs: what an
//! object's values are, wherever its class was declared (a package or
//! source).

use std::sync::Arc;

/// `CPF_ExportObject`: the object it refers to is exported with it.
pub const CPF_EXPORT_OBJECT: u32 = 0x0000_0008;
/// `CPF_Edit`: the property is shown in the editor's property window
/// (`var()`).
pub const CPF_EDIT: u32 = 0x0000_0001;
/// `CPF_EditConst`: the editor shows the property but doesn't let it be
/// changed (`var() editconst`).
pub const CPF_EDIT_CONST: u32 = 0x0002_0000;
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

    /// The value that `text` means, as a user would write it: a value's
    /// name (as [`Enum::value`]), the name without what the enum's values
    /// start with (`World` for `LODSET_World`: the part after a `_`), or its
    /// number.
    pub fn find(&self, text: &str) -> Option<u8> {
        self.value(text)
            .or_else(|| {
                let suffix = format!("_{}", text.to_ascii_lowercase());
                let position = self
                    .values
                    .iter()
                    .position(|value| value.to_ascii_lowercase().ends_with(&suffix));
                position.and_then(|i| u8::try_from(i).ok())
            })
            .or_else(|| {
                text.parse::<u8>()
                    .ok()
                    .filter(|&n| usize::from(n) < self.values.len())
            })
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
    /// An object or a class, and the class of the objects it holds (an
    /// object property's `Engine.Material`; a class property's
    /// `Core.Class`, with the classes it holds extending `meta_class`), by
    /// path, where it's known.
    Object {
        class: Option<String>,
        meta_class: Option<String>,
    },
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
    /// An object property whose class isn't known.
    pub const OBJECT: Type = Type::Object {
        class: None,
        meta_class: None,
    };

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
    /// Its editor category (`var(Category)`; `var()` is the declaring
    /// class's name), if it's in one.
    pub category: Option<String>,
    /// Its comment (`CPF_CommentString`), if it has one.
    pub comment: Option<String>,
    /// The class or struct that declares it, by path (`Engine.Actor`), where
    /// it's known.
    pub declared_by: Option<String>,
    pub ty: Type,
}

impl Property {
    /// A property with no category, comment or declaring class.
    pub fn new(name: impl Into<String>, array_dim: usize, flags: u32, ty: Type) -> Property {
        Property {
            name: name.into(),
            array_dim,
            flags,
            category: None,
            comment: None,
            declared_by: None,
            ty,
        }
    }

    /// Whether it's in an editor category (`var()`), which exports it even
    /// if it's native or transient.
    pub fn has_category(&self) -> bool {
        self.category.is_some()
    }

    /// Whether the editor's property window shows it (`CPF_Edit`).
    pub fn is_editable(&self) -> bool {
        self.flags & CPF_EDIT != 0
    }

    /// Whether the engine stores its value (`UProperty::ShouldSerializeValue`):
    /// it isn't native or transient.
    pub fn is_stored(&self) -> bool {
        self.flags & (CPF_NATIVE | CPF_TRANSIENT) == 0
    }

    /// Whether it's exported as text (`UProperty::Port`).
    pub fn is_ported(&self) -> bool {
        (self.has_category() || self.flags & (CPF_NATIVE | CPF_TRANSIENT) == 0)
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
