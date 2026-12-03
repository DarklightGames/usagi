//! Classes from compiled packages: [`CompiledClasses`] is a
//! [`ClassSource`], so [`Defaults`](crate::Defaults) works out a class's
//! defaults through its superclasses, in whichever packages they are.
//!
//! A class's layout comes from its and its superclasses' property
//! declarations, and its own defaults are its tagged properties, each of
//! which replaces one element, as `UStruct::SerializeTaggedProperties` loads
//! them.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use usagi_pkg::Enum as EnumData;
use usagi_pkg::{
    Decl, NativeStruct, ObjectRef, Package, Packages, PropertyType, Reading, Scope, StructRef,
    Type as DeclType,
};

use crate::defaults::MAX_CHAIN;
use crate::{ClassSource, Defaults, Enum, Layout, ObjectPath, Property, Type, Value, Values};

/// Classes and structs read from a set of packages, with their layouts and
/// enums worked out once and kept.
#[derive(Debug)]
pub struct CompiledClasses {
    packages: Arc<Packages>,
    /// Layouts of classes and structs, by package (lowercase) and export.
    layouts: RwLock<HashMap<(String, usize), Option<Arc<Layout>>>>,
    /// Enums' values, by package (lowercase) and export.
    enums: RwLock<HashMap<(String, usize), Option<Arc<Enum>>>>,
    /// Layouts of classes and structs declared in C++, by path.
    natives: RwLock<HashMap<&'static str, Option<Arc<Layout>>>>,
}

impl ClassSource for CompiledClasses {
    type Class = Scope;

    fn layout(&self, class: &Scope) -> Option<Arc<Layout>> {
        self.class_layout(class, 0)
    }

    fn parent(&self, class: &Scope) -> Option<Option<Scope>> {
        self.packages.superclass(class)
    }

    fn apply(&self, class: &Scope, values: &mut Values) -> Option<()> {
        let package = &class.package;
        for property in self.packages.properties(package, class.export).ok()? {
            let property = property.ok()?;
            self.apply_property(package, &property, values);
        }
        Some(())
    }
}

impl CompiledClasses {
    pub fn new(packages: Arc<Packages>) -> CompiledClasses {
        CompiledClasses {
            packages,
            layouts: RwLock::default(),
            enums: RwLock::default(),
            natives: RwLock::default(),
        }
    }

    /// The packages the classes are read from.
    pub fn packages(&self) -> &Arc<Packages> {
        &self.packages
    }

    /// The layout of a class or struct: its own properties, then its
    /// superclasses', in the order the engine goes through them. `None` if
    /// one of them can't be read.
    fn class_layout(&self, scope: &Scope, depth: usize) -> Option<Arc<Layout>> {
        let key = (scope.package.name.to_lowercase(), scope.export);
        if let Some(layout) = self.layouts.read().expect("lock").get(&key) {
            return layout.clone();
        }
        let layout = (depth <= MAX_CHAIN)
            .then(|| self.read_layout(scope, depth))
            .flatten()
            .map(Arc::new);
        self.layouts
            .write()
            .expect("lock")
            .insert(key, layout.clone());
        layout
    }

    /// The layout of a class or struct the engine declares in C++ (see
    /// [`usagi_pkg::NATIVE_CLASSES`]): its own properties, then its
    /// superclasses'. `None` if one of them can't be found or read.
    pub fn native_layout(&self, native: &NativeStruct) -> Option<Arc<Layout>> {
        if let Some(layout) = self.natives.read().expect("lock").get(native.path) {
            return layout.clone();
        }
        let layout = self.read_native_layout(native).map(Arc::new);
        self.natives
            .write()
            .expect("lock")
            .insert(native.path, layout.clone());
        layout
    }

    fn read_native_layout(&self, native: &NativeStruct) -> Option<Layout> {
        let mut properties: Vec<Property> = native
            .properties
            .iter()
            .map(|decl| self.property(decl, native.path, 0))
            .collect();
        // The table's classes don't loop.
        if let Some(parent) = native.superclass {
            let parent = match self.packages.find_class(parent)? {
                StructRef::Script(scope) => self.class_layout(&scope, 0)?,
                StructRef::Native(parent) => self.native_layout(&parent)?,
            };
            properties.extend(parent.properties().iter().cloned());
        }
        Some(Layout::new(native.name(), properties))
    }

    /// The defaults of a class the engine declares in C++: its
    /// superclass's, with those its `StaticConstructor` sets. `package` is
    /// where the values' objects are. `None` if they can't be known.
    pub fn native_defaults<S: ClassSource<Class = Scope>>(
        &self,
        defaults: &Defaults<S>,
        package: &Package,
        native: &NativeStruct,
    ) -> Option<Arc<Values>> {
        let layout = self.native_layout(native)?;
        let parent = native.superclass.expect("a class extends another");
        let parent = match self
            .packages
            .find_class(parent)
            .expect("its layout was found")
        {
            StructRef::Script(scope) => defaults.of(&scope)?,
            StructRef::Native(parent) => self.native_defaults(defaults, package, &parent)?,
        };
        let mut values = Values::inherit(Arc::clone(&layout), &parent);
        for (name, value) in &native.defaults {
            let i = layout.find(name).expect("a default is of a property");
            let ty = &layout.properties()[i].ty;
            values.set(i, 0, self.object_value(package, ty, value));
        }
        Some(Arc::new(values))
    }

    fn read_layout(&self, scope: &Scope, depth: usize) -> Option<Layout> {
        let package = &scope.package;
        let export = ObjectRef::Export(scope.export);
        let declared_by = package.full_path(export).expect("an export");
        let mut properties: Vec<Property> = self
            .packages
            .own_properties(scope)?
            .iter()
            .map(|decl| self.property(decl, &declared_by, depth))
            .collect();
        if let Some(parent) = self.packages.superclass(scope)? {
            let parent = self.class_layout(&parent, depth + 1)?;
            properties.extend(parent.properties().iter().cloned());
        }
        let name = package.object_name(export).expect("an export");
        Some(Layout::new(name, properties))
    }

    fn property(&self, decl: &Decl, declared_by: &str, depth: usize) -> Property {
        Property {
            name: decl.name.clone(),
            array_dim: usize::try_from(decl.array_dim).unwrap_or(0),
            flags: decl.flags,
            category: (!decl.category.eq_ignore_ascii_case("None")).then(|| decl.category.clone()),
            comment: decl.comment.clone(),
            declared_by: Some(declared_by.to_string()),
            ty: self.object_type(&decl.ty, depth),
        }
    }

    /// A declaration's type as the runtime has it: with its struct's
    /// layout and its enum's values.
    fn object_type(&self, ty: &DeclType, depth: usize) -> Type {
        match ty {
            DeclType::Byte(enumeration) => Type::Byte(
                enumeration
                    .as_ref()
                    .and_then(|scope| self.enumeration(scope)),
            ),
            DeclType::Int => Type::Int,
            DeclType::Bool => Type::Bool,
            DeclType::Float => Type::Float,
            DeclType::Object { class, meta_class } => Type::Object {
                class: class.clone(),
                meta_class: meta_class.clone(),
            },
            DeclType::Name => Type::Name,
            DeclType::Str => Type::Str,
            DeclType::Delegate => Type::Delegate,
            DeclType::Pointer => Type::Pointer,
            DeclType::Map => Type::Map,
            DeclType::Array(inner) => Type::Array(Box::new(self.object_type(inner, depth))),
            DeclType::Struct(_, Some(StructRef::Script(scope))) => {
                match self.class_layout(scope, depth + 1) {
                    Some(layout) => Type::Struct(layout),
                    None => Type::Unknown,
                }
            }
            DeclType::Struct(_, Some(StructRef::Native(native))) => Type::Struct(
                self.native_layout(native)
                    .expect("a struct declared in C++ extends nothing"),
            ),
            DeclType::Struct(_, None) | DeclType::FixedArray(..) | DeclType::Unknown => {
                Type::Unknown
            }
        }
    }

    /// An enum's values; `None` if they can't be read. An enum that can't
    /// be read leaves its bytes as numbers.
    fn enumeration(&self, scope: &Scope) -> Option<Arc<Enum>> {
        let key = (scope.package.name.to_lowercase(), scope.export);
        if let Some(enumeration) = self.enums.read().expect("lock").get(&key) {
            return enumeration.clone();
        }
        let package = &scope.package;
        let enumeration = package
            .native_start(scope.export)
            .and_then(|start| package.read_native::<EnumData>(scope.export, start))
            .ok()
            .map(|(data, _)| {
                Arc::new(Enum {
                    name: package
                        .object_name(ObjectRef::Export(scope.export))
                        .expect("an export")
                        .to_string(),
                    values: data
                        .names
                        .iter()
                        .map(|name| package.name(name.0 as usize).to_string())
                        .collect(),
                })
            });
        self.enums
            .write()
            .expect("lock")
            .insert(key, enumeration.clone());
        enumeration
    }

    /// Applies a tagged property to `values`, as the engine loads it: it
    /// replaces its element, if the engine reads it.
    fn apply_property(
        &self,
        package: &Package,
        property: &usagi_pkg::Property,
        values: &mut Values,
    ) {
        if property.reading == Reading::Skipped {
            return;
        }
        // The engine reads it, so it's declared in the class or struct, or a
        // superclass, which are all in the layout.
        let i = values
            .layout()
            .find(&property.name)
            .expect("a property the engine reads is in the layout");
        let layout = Arc::clone(values.layout());
        let declared = &layout.properties()[i];
        let index = property.array_index as usize;
        // A value that couldn't be read by its declaration is unknown.
        let value_of = |ty: &Type| match property.reading {
            Reading::Declared => self.object_value(package, ty, &property.value),
            _ => Value::Unknown,
        };
        match &declared.ty {
            // Old packages: an element of a static array that became
            // dynamic, which grows the array to hold it.
            Type::Array(inner) if property.kind != PropertyType::Array => {
                let value = value_of(inner);
                // An array whose value is already unknown stays so.
                if let Some(Value::Array(elements)) = values.get_mut(i, 0) {
                    if elements.len() <= index {
                        elements.resize(index + 1, Value::zero(inner));
                    }
                    elements[index] = value;
                }
            }
            ty => {
                let value = value_of(ty);
                values.set(i, index, value);
            }
        }
    }

    /// A value read from a package, as the runtime has it, by its type:
    /// [`Value::Unknown`] if it doesn't fit it.
    fn object_value(&self, package: &Package, ty: &Type, value: &usagi_pkg::Value) -> Value {
        use usagi_pkg::Value as P;
        match (ty, value) {
            (Type::Byte(_), P::Byte(b)) => Value::Byte(*b),
            (Type::Int | Type::Pointer, P::Int(i)) => Value::Int(*i),
            (Type::Bool, P::Bool(b)) => Value::Bool(*b),
            (Type::Float, P::Float(f)) => Value::Float(*f),
            (Type::Object { .. }, P::Object(object)) => {
                Value::Object(object_path(package, *object))
            }
            (Type::Name, P::Name(name)) => Value::Name(name.clone()),
            (Type::Str, P::Str(text)) => Value::Str(text.clone()),
            (Type::Delegate, P::Delegate { object, function }) => Value::Delegate {
                object: object_path(package, *object),
                function: function.clone(),
            },
            (Type::Struct(layout), P::Vector { x, y, z }) => struct_of(
                layout,
                &[
                    ("X", Value::Float(*x)),
                    ("Y", Value::Float(*y)),
                    ("Z", Value::Float(*z)),
                ],
            ),
            (Type::Struct(layout), P::Rotator { pitch, yaw, roll }) => struct_of(
                layout,
                &[
                    ("Pitch", Value::Int(*pitch)),
                    ("Yaw", Value::Int(*yaw)),
                    ("Roll", Value::Int(*roll)),
                ],
            ),
            (Type::Struct(layout), P::Color { r, g, b, a }) => struct_of(
                layout,
                &[
                    ("B", Value::Byte(*b)),
                    ("G", Value::Byte(*g)),
                    ("R", Value::Byte(*r)),
                    ("A", Value::Byte(*a)),
                ],
            ),
            (Type::Struct(layout), P::Struct(members)) => {
                self.struct_value(package, layout, members)
            }
            (Type::Array(inner), P::List(elements)) => Value::Array(
                elements
                    .iter()
                    .map(|element| self.object_value(package, inner, element))
                    .collect(),
            ),
            _ => Value::Unknown,
        }
    }

    /// A struct's value from its members: zero, with each member the engine
    /// reads set.
    fn struct_value(
        &self,
        package: &Package,
        layout: &Arc<Layout>,
        members: &[usagi_pkg::Property],
    ) -> Value {
        let mut values = Values::zero(Arc::clone(layout));
        for member in members {
            self.apply_property(package, member, &mut values);
        }
        Value::Struct(values.into_slots())
    }
}

/// A struct's value from some of its members, by name; zero for the rest.
fn struct_of(layout: &Arc<Layout>, members: &[(&str, Value)]) -> Value {
    let mut values = Values::zero(Arc::clone(layout));
    for (name, value) in members {
        match layout.find(name) {
            Some(i) => {
                values.set(i, 0, value.clone());
            }
            None => return Value::Unknown,
        }
    }
    Value::Struct(values.into_slots())
}

/// An object reference in a package, by its class and path.
pub(crate) fn object_path(package: &Package, object: ObjectRef) -> Option<ObjectPath> {
    package
        .object_class_name(object)
        .zip(package.full_path(object))
        .map(|(class, path)| ObjectPath::new(class, path))
}
