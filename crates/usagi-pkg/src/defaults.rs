//! Classes' defaults from compiled packages: [`Packages`] is a
//! [`ClassSource`], so [`usagi_object::Defaults`] works out a class's
//! defaults through its superclasses, in whichever packages they are.
//!
//! A class's layout comes from its and its superclasses' property
//! declarations, and its own defaults are its tagged properties, each of
//! which replaces one element, as `UStruct::SerializeTaggedProperties` loads
//! them.

use std::sync::Arc;

use usagi_object::{ClassSource, Enum, Layout, ObjectPath, Property, Type, Value, Values};

use crate::class::Enum as EnumData;
use crate::packages::{Decl, MAX_CHAIN, Packages, Scope, Type as DeclType};
use crate::properties::{self, PropertyType, Reading};
use crate::{ObjectRef, Package};

impl ClassSource for Packages {
    type Class = Scope;

    fn layout(&self, class: &Scope) -> Option<Arc<Layout>> {
        self.class_layout(class, 0)
    }

    fn parent(&self, class: &Scope) -> Option<Option<Scope>> {
        self.struct_info(class)?.super_scope.clone()
    }

    fn apply(&self, class: &Scope, values: &mut Values) -> Option<()> {
        let package = &class.package;
        for property in self.properties(package, class.export).ok()? {
            let property = property.ok()?;
            self.apply_property(package, &property, values);
        }
        Some(())
    }
}

impl Packages {
    /// The layout of a class or struct: its properties and its
    /// superclasses', in the order the engine goes through them. `None` if
    /// one of them can't be read.
    fn class_layout(&self, scope: &Scope, depth: usize) -> Option<Arc<Layout>> {
        let key = (scope.package.name.to_lowercase(), scope.export);
        if let Some(layout) = self.layouts.read().expect("lock").get(&key) {
            return layout.clone();
        }
        let layout = (depth <= MAX_CHAIN)
            .then(|| self.struct_properties(scope))
            .flatten()
            .map(|decls| {
                let properties = decls
                    .iter()
                    .map(|decl| self.property(decl, depth))
                    .collect();
                let name = scope
                    .package
                    .object_name(ObjectRef::Export(scope.export))
                    .expect("an export");
                Arc::new(Layout::new(name, properties))
            });
        self.layouts
            .write()
            .expect("lock")
            .insert(key, layout.clone());
        layout
    }

    fn property(&self, decl: &Decl, depth: usize) -> Property {
        Property {
            name: decl.name.clone(),
            array_dim: usize::try_from(decl.array_dim).unwrap_or(0),
            flags: decl.flags,
            has_category: !decl.category.eq_ignore_ascii_case("None"),
            ty: self.object_type(&decl.ty, depth),
        }
    }

    /// A declaration's type as `usagi_object` has it: with its struct's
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
            DeclType::Object => Type::Object,
            DeclType::Name => Type::Name,
            DeclType::Str => Type::Str,
            DeclType::Delegate => Type::Delegate,
            DeclType::Pointer => Type::Pointer,
            DeclType::Map => Type::Map,
            DeclType::Array(inner) => Type::Array(Box::new(self.object_type(inner, depth))),
            DeclType::Struct(_, Some(scope)) => match self.class_layout(scope, depth + 1) {
                Some(layout) => Type::Struct(layout),
                None => Type::Unknown,
            },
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
        property: &properties::Property,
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

    /// A value read from a package, as `usagi_object` has it, by its type:
    /// [`Value::Unknown`] if it doesn't fit it.
    fn object_value(&self, package: &Package, ty: &Type, value: &properties::Value) -> Value {
        use properties::Value as P;
        match (ty, value) {
            (Type::Byte(_), P::Byte(b)) => Value::Byte(*b),
            (Type::Int | Type::Pointer, P::Int(i)) => Value::Int(*i),
            (Type::Bool, P::Bool(b)) => Value::Bool(*b),
            (Type::Float, P::Float(f)) => Value::Float(*f),
            (Type::Object, P::Object(object)) => Value::Object(object_path(package, *object)),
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
        members: &[properties::Property],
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
fn object_path(package: &Package, object: ObjectRef) -> Option<ObjectPath> {
    package
        .object_class_name(object)
        .zip(package.full_path(object))
        .map(|(class, path)| ObjectPath::new(class, path))
}
