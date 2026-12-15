//! A class's default properties as the engine saves them: the tagged
//! properties that differ from its superclass's (`UClass::Serialize`,
//! `UStruct::SerializeTaggedProperties`), after the record of the class.
//!
//! The values are worked out by [`usagi_runtime::Defaults`] from the class's
//! `defaultproperties`, imported as UCC imports them, over the package being
//! built and the compiled ones its classes extend.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use usagi_pkg::archive::{NameRef, SaveHooks};
use usagi_pkg::{Names, ObjectRef, Property, PropertyType, Reading, Scope, Value as Pv};
use usagi_runtime::import::{DefaultProperties, Found, Resolve, import_properties};
use usagi_runtime::{ClassSource, CompiledClasses, Layout, ObjectPath, Type, Value, Values};

use crate::env::{Env, Field};
use crate::{Result, bail};

/// A class's default tags, filled in once every class is built, and the
/// indexes of the names they use (by lowercase name).
#[derive(Default)]
pub(crate) struct DefaultTags {
    pub tags: Vec<Property>,
    pub names: HashMap<String, NameRef>,
}

pub(crate) type DefaultSlot = Arc<Mutex<DefaultTags>>;

/// The classes of the package being built and the compiled ones, as a
/// source of classes' defaults: the built classes' own come from their
/// `defaultproperties`.
pub(crate) struct Building {
    pub compiled: CompiledClasses,
    pub env: Env,
    /// The source classes' `defaultproperties`, by lowercase package name
    /// and export.
    pub texts: HashMap<(String, usize), (String, DefaultProperties)>,
    /// Objects (`path|class`, lower case) in the engine's global object
    /// array, the order they were made in (empty when not known).
    pub global_objects: HashMap<String, usize>,
    /// The game's `.ini` files, which UCC applies to the defaults of the
    /// classes it loaded from packages (`UObject::LoadConfig`).
    pub config: Option<Arc<Config>>,
    /// Where the lookups by load order are noted, if anywhere.
    pub queries: Option<QueryLog>,
}

/// Where lookups by load order are noted.
pub(crate) type QueryLog = Arc<std::sync::Mutex<Vec<LoadOrderQuery>>>;

/// A lookup of an object by its name among the packages loaded so far
/// ([`loaded_named_by_load_order`]), whose answer depends on what was loaded
/// before it, and in what order: what was asked, how many packages had been
/// asked for since the build started (`Packages::request_count`), and the
/// answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadOrderQuery {
    pub requests: usize,
    pub class: Option<String>,
    pub name: String,
    pub answer: Option<String>,
}

/// The `.ini` files that give config properties' values, and which packages
/// were loaded (not compiled) when UCC started, whose classes load them.
#[derive(Debug, Clone, Default)]
pub struct Config {
    /// The game's main file, `System`.
    pub system: Option<usagi_runtime::ini::Ini>,
    /// The user's, `User`.
    pub user: Option<usagi_runtime::ini::Ini>,
    /// The packages loaded, by lower case name.
    pub loaded: std::collections::HashSet<String>,
}

impl ClassSource for Building {
    type Class = Scope;

    fn layout(&self, class: &Scope) -> Option<Arc<Layout>> {
        self.compiled.layout(class)
    }

    fn parent(&self, class: &Scope) -> Option<Option<Scope>> {
        self.compiled.parent(class)
    }

    fn apply(&self, class: &Scope, values: &mut Values) -> Option<()> {
        let key = (class.package.name.to_lowercase(), class.export);
        match self.texts.get(&key) {
            Some((name, parsed)) => {
                self.import(class, name, &parsed.assignments, values);
                Some(())
            }
            None => {
                self.compiled.apply(class, values)?;
                self.load_config(class, values);
                Some(())
            }
        }
    }
}

const CPF_CONFIG: u32 = 0x0000_4000;
const CPF_GLOBAL_CONFIG: u32 = 0x0004_0000;

impl Building {
    /// A loaded class's config properties take the values in the `.ini`
    /// (`UObject::LoadConfig`, which a class runs as it's loaded): each from
    /// the section of the class, or of the class that declares it if it's
    /// `globalconfig`, in the class's file.
    fn load_config(&self, class: &Scope, values: &mut Values) {
        let Some(config) = &self.config else {
            return;
        };
        if !config.loaded.contains(&class.package.name.to_lowercase()) {
            return;
        }
        let Ok(info) = self.compiled.class_info(class) else {
            return;
        };
        let ini = match info.config_name.as_deref().unwrap_or("System") {
            n if n.eq_ignore_ascii_case("System") => &config.system,
            n if n.eq_ignore_ascii_case("User") => &config.user,
            _ => return,
        };
        let Some(ini) = ini else {
            return;
        };
        let layout = Arc::clone(values.layout());
        let class_name = info.path.rsplit('.').next().unwrap_or_default().to_string();
        let resolver = Resolver {
            building: self,
            class,
        };
        for (p, property) in layout.properties().iter().enumerate() {
            if property.flags & CPF_CONFIG == 0 {
                continue;
            }
            let section = if property.flags & CPF_GLOBAL_CONFIG != 0 {
                match &property.declared_by {
                    Some(owner) => owner.clone(),
                    None => continue,
                }
            } else {
                info.path.clone()
            };
            let mut assignments = Vec::new();
            let assignment =
                |index: Option<i32>, value: String| usagi_runtime::import::Assignment {
                    span: 0..0,
                    name: property.name.clone(),
                    index,
                    value,
                };
            if matches!(property.ty, usagi_runtime::Type::Array(_)) {
                let list = ini.values(&section, &property.name, usagi_runtime::ini::Op::Set);
                if list.is_empty() {
                    continue;
                }
                values.set(p, 0, usagi_runtime::Value::Array(Vec::new()));
                for (i, value) in list.into_iter().enumerate() {
                    assignments.push(assignment(Some(i as i32), value));
                }
            } else {
                for index in 0..property.array_dim {
                    let key = if property.array_dim == 1 {
                        property.name.clone()
                    } else {
                        format!("{}[{index}]", property.name)
                    };
                    let Some(value) = ini
                        .values(&section, &key, usagi_runtime::ini::Op::Set)
                        .pop()
                    else {
                        continue;
                    };
                    assignments.push(assignment(
                        (property.array_dim > 1).then_some(index as i32),
                        value,
                    ));
                }
            }
            import_properties(values, &assignments, &class_name, &resolver);
        }
    }
}

impl Building {
    /// Imports assignments into `values`, as made in `class`'s defaults.
    pub fn import(
        &self,
        class: &Scope,
        name: &str,
        assignments: &[usagi_runtime::import::Assignment],
        values: &mut Values,
    ) {
        let resolver = Resolver {
            building: self,
            class,
        };
        import_properties(values, assignments, name, &resolver);
    }
}

struct Resolver<'e> {
    building: &'e Building,
    class: &'e Scope,
}

impl Resolver<'_> {
    /// A delegate set to a function of one of the class's `Begin Object`
    /// blocks (`Object.Function`): the block, and the function of its class.
    fn sub_delegate(&self, object: &str, function: &str) -> Found<(ObjectPath, String)> {
        let env = &self.building.env;
        let mut current = Some(self.class.clone());
        while let Some(scope) = current {
            let key = (scope.package.name.to_lowercase(), scope.export);
            let sub = self.building.texts.get(&key).and_then(|(_, parsed)| {
                parsed.subobjects.iter().find(|s| {
                    s.name
                        .as_deref()
                        .is_some_and(|n| n.eq_ignore_ascii_case(object))
                })
            });
            if let Some(sub) = sub {
                let Some(class_name) = sub.class.as_deref() else {
                    return Found::Unknown;
                };
                let Ok(class) = env.find_class_by_name(&scope, class_name) else {
                    return Found::Unknown;
                };
                return match env.find_field(&class, function) {
                    Ok(Some(Field::Function(found))) => Found::Is((
                        ObjectPath::new(
                            env.path(&class),
                            format!("{}.{}", env.path(&scope), object),
                        ),
                        found.name.clone(),
                    )),
                    Ok(_) => Found::Missing,
                    Err(_) => Found::Unknown,
                };
            }
            // A block of a compiled superclass.
            if let Some(found) = self.compiled_sub_delegate(&scope, object, function) {
                return found;
            }
            current = self.building.compiled.parent(&scope).flatten();
        }
        // A block of another class of the package, made before.
        let own_package = self.class.package.name.as_str();
        for ((package, _), (owner, parsed)) in &self.building.texts {
            let Some(sub) = parsed.subobjects.iter().find(|s| {
                s.name
                    .as_deref()
                    .is_some_and(|n| n.eq_ignore_ascii_case(object))
            }) else {
                continue;
            };
            if !package.eq_ignore_ascii_case(own_package) {
                continue;
            }
            let Some(class_name) = sub.class.as_deref() else {
                continue;
            };
            let Ok(class) = env.find_class_by_name(self.class, class_name) else {
                continue;
            };
            if let Ok(Some(Field::Function(found))) = env.find_field(&class, function) {
                return Found::Is((
                    ObjectPath::new(env.path(&class), format!("{own_package}.{owner}.{object}")),
                    found.name.clone(),
                ));
            }
        }
        // A class's own name: its function.
        if let Ok(class) = env.find_class_by_name(self.class, object) {
            return match env.find_field(&class, function) {
                Ok(Some(Field::Function(found))) => Found::Is((
                    ObjectPath::new("Class", env.path(&class)),
                    found.name.clone(),
                )),
                Ok(_) => Found::Missing,
                Err(_) => Found::Unknown,
            };
        }
        Found::Unknown
    }

    /// `sub_delegate` for an object made by a compiled class's defaults.
    fn compiled_sub_delegate(
        &self,
        scope: &Scope,
        object: &str,
        function: &str,
    ) -> Option<Found<(ObjectPath, String)>> {
        let env = &self.building.env;
        let loaded = self.building.compiled.packages().get(&scope.package.name)?;
        let (i, export) = loaded.exports().iter().enumerate().find(|(_, e)| {
            e.outer == ObjectRef::Export(scope.export)
                && loaded.name(e.object_name).eq_ignore_ascii_case(object)
        })?;
        let class_path = loaded.full_path(export.class)?;
        let class = env.find_class_by_name(scope, &class_path).ok()?;
        let path = loaded.full_path(ObjectRef::Export(i))?;
        Some(match env.find_field(&class, function) {
            Ok(Some(Field::Function(found))) => {
                Found::Is((ObjectPath::new(env.path(&class), path), found.name.clone()))
            }
            Ok(_) => Found::Missing,
            Err(_) => Found::Unknown,
        })
    }

    /// The full path of the object a bare name stands for: of those UCC has
    /// loaded (the engine's global object array, when it's known), the one
    /// made last, of the class if there is one.
    fn loaded_named(&self, class: Option<&str>, name: &str) -> Option<String> {
        if self.building.global_objects.is_empty() {
            return self.loaded_named_by_load_order(class, name);
        }
        let suffix = format!(".{}|", name.to_lowercase());
        let wanted = class.map(|c| format!("|{}", c.to_lowercase()));
        let mut best: Option<(bool, usize, &str)> = None;
        for (key, &at) in &self.building.global_objects {
            let Some(path) = key
                .split('|')
                .next()
                .filter(|p| format!("{p}|").ends_with(&suffix))
            else {
                continue;
            };
            let other = !wanted.as_ref().is_some_and(|w| key.ends_with(w.as_str()));
            if key.ends_with("|package") {
                continue;
            }
            let better = best
                .is_none_or(|(o, a, _)| (other, std::cmp::Reverse(at)) < (o, std::cmp::Reverse(a)));
            if better {
                best = Some((other, at, path));
            }
        }
        let (_, _, lower) = best?;
        let package = lower.split('.').next()?;
        let loaded = self.building.compiled.packages().get(package)?;
        (0..loaded.exports().len()).find_map(|i| {
            let full = loaded.full_path(ObjectRef::Export(i))?;
            (full.to_lowercase() == lower).then_some(full)
        })
    }

    /// [`loaded_named`](Self::loaded_named) without the global object
    /// array: the objects of the packages loaded so far, the newest package
    /// first (a package named `Package.Name` earlier, as a value or by the
    /// code, is loaded, as UCC loads it), and in a package the last export
    /// first. One of the class given, if any, else the first of the name.
    fn loaded_named_by_load_order(&self, class: Option<&str>, name: &str) -> Option<String> {
        let packages = self.building.compiled.packages();
        let requests = packages.request_count();
        let answer = loaded_named_by_load_order(packages, class, name);
        if let Some(queries) = &self.building.queries {
            queries.lock().expect("lock").push(LoadOrderQuery {
                requests,
                class: class.map(str::to_string),
                name: name.to_string(),
                answer: answer.clone(),
            });
        }
        answer
    }

    /// The full path of the object `Package.Name` stands for when the package
    /// has it in a group (`Package.Group.Name`) and not at that path: UCC
    /// finds objects by name within a package. Of the class given, if any.
    fn in_group(&self, class: Option<&str>, path: &str) -> Option<String> {
        let (package, rest) = path.split_once('.')?;
        if package.eq_ignore_ascii_case(&self.class.package.name) {
            return None;
        }
        // Whatever groups are named, the object is found by its name.
        let name = rest.rsplit('.').next().unwrap_or(rest);
        let loaded = self.building.compiled.packages().get(package)?;
        let wanted = class.map(str::to_lowercase);
        let suffix = format!(".{}", name.to_lowercase());
        let mut exact = false;
        let mut found: Vec<(bool, Option<usize>, usize, String)> = Vec::new();
        // Only the objects of that name can be it.
        let index = self.building.compiled.packages().export_index(package)?;
        let named = index.by_name.get(&name.to_lowercase());
        for &i in named.into_iter().flatten() {
            let export = &loaded.exports()[i];
            let Some(full) = loaded.full_path(ObjectRef::Export(i)) else {
                continue;
            };
            let class_name = loaded
                .full_path(export.class)
                .map(|p| p.rsplit('.').next().unwrap_or_default().to_lowercase())
                .unwrap_or_default();
            if class_name == "package" {
                continue;
            }
            let of_class = wanted.as_ref().is_none_or(|w| *w == class_name);
            let lower = full.to_lowercase();
            let is_exact = lower == path.to_lowercase();
            // `Package.Name` is looked up by its name, so an object of that
            // name in a group competes with one in the package itself.
            if is_exact && rest.contains('.') {
                exact = true;
            } else if lower.starts_with(&package.to_lowercase()) && lower.ends_with(&suffix) {
                let class_key = format!("{lower}|{class_name}");
                let global = self.building.global_objects.get(&class_key).copied();
                found.push((!of_class, global, i, full));
            }
        }
        if exact {
            return None;
        }
        // The shallowest path; of those, the last made, which the engine's
        // hash finds first (by the global object array if it's known, else
        // by the order in the package).
        found
            .into_iter()
            .min_by_key(|(other, global, i, _)| (*other, std::cmp::Reverse(global.unwrap_or(*i))))
            .map(|(_, _, _, p)| p)
            .filter(|p| !p.eq_ignore_ascii_case(path))
    }

    /// Whether the class or a superclass in source has a `Begin Object` block
    /// of that name.
    fn subobject_named(&self, name: &str) -> bool {
        let mut current = Some(self.class.clone());
        while let Some(scope) = current {
            let key = (scope.package.name.to_lowercase(), scope.export);
            if let Some((_, parsed)) = self.building.texts.get(&key) {
                if parsed.subobjects.iter().any(|s| {
                    s.name
                        .as_deref()
                        .is_some_and(|n| n.eq_ignore_ascii_case(name))
                }) {
                    return true;
                }
            }
            current = self.building.compiled.parent(&scope).flatten();
        }
        false
    }
}

impl Resolve for Resolver<'_> {
    fn object(&self, class: Option<&str>, path: &str) -> Found<ObjectPath> {
        let env = &self.building.env;
        if class.is_some_and(|c| c.eq_ignore_ascii_case("Class")) {
            return match env.find_class_by_name(self.class, path) {
                Ok(found) => Found::Is(ObjectPath::new("Class", env.path(&found))),
                Err(_) if path.contains('.') => Found::Is(ObjectPath::new("Class", path)),
                // A class of a package UCC has loaded, found by its name.
                Err(_) => match self.loaded_named(Some("class"), path) {
                    Some(found) => Found::Is(ObjectPath::new("Class", found)),
                    None => Found::Unknown,
                },
            };
        }
        // `Package.Name` for one of this class's `Begin Object` blocks names
        // it, as UCC finds an object by its name alone when the package has
        // no such object itself.
        let own = self.class.package.name.as_str();
        let path = match path.split_once('.') {
            Some((package, rest))
                if package.eq_ignore_ascii_case(own)
                    && !rest.contains('.')
                    && self.subobject_named(rest) =>
            {
                rest
            }
            _ => path,
        };
        if path.contains('.') {
            let found = self
                .in_group(class, path)
                .unwrap_or_else(|| path.to_string());
            return Found::Is(ObjectPath::new(class.unwrap_or("Object"), found));
        }
        // A subobject of the class's `defaultproperties`, or of a
        // superclass's, by its name.
        let mut current = Some(self.class.clone());
        while let Some(scope) = current {
            let key = (scope.package.name.to_lowercase(), scope.export);
            if let Some((_, parsed)) = self.building.texts.get(&key) {
                let found = parsed.subobjects.iter().find(|s| {
                    s.name
                        .as_deref()
                        .is_some_and(|n| n.eq_ignore_ascii_case(path))
                });
                if let Some(sub) = found {
                    return Found::Is(ObjectPath::new(
                        sub.class.as_deref().or(class).unwrap_or("Object"),
                        format!("{}.{}", env.path(&scope), path),
                    ));
                }
            }
            current = self.building.compiled.parent(&scope).flatten();
        }
        match self.loaded_named(class, path) {
            Some(found) => Found::Is(ObjectPath::new(class.unwrap_or("Object"), found)),
            None => Found::Unknown,
        }
    }

    fn delegate(&self, object: &str, function: &str) -> Found<(ObjectPath, String)> {
        // The assignment's value is the class's own name and the function
        // (`ImportProperties` puts the class's name before a bare name).
        let env = &self.building.env;
        let own = env.path(self.class);
        if !own
            .rsplit('.')
            .next()
            .is_some_and(|n| n.eq_ignore_ascii_case(object))
        {
            return self.sub_delegate(object, function);
        }
        match env.find_field(self.class, function) {
            Ok(Some(Field::Function(found))) => {
                Found::Is((ObjectPath::new("Class", own), found.name.clone()))
            }
            Ok(_) => Found::Missing,
            Err(_) => Found::Unknown,
        }
    }
}

/// The tags of a class's values that differ from its parent's, in the
/// layout's order. `object` gives the reference to an object by path.
pub(crate) fn tags(
    values: &Values,
    parent: Option<&Values>,
    object: &mut dyn FnMut(&ObjectPath) -> Result<ObjectRef>,
) -> Result<Vec<Property>> {
    let mut out = Vec::new();
    for change in values.changes(parent) {
        let property = &values.layout().properties()[change.property];
        if !change.known {
            bail!("{}'s value isn't known", property.name);
        }
        let value = values
            .get(change.property, change.index)
            .expect("a change is of an element");
        let (kind, struct_name, value) = convert(&property.ty, value, object)
            .map_err(|e| crate::CompileError::new(format!("{}: {}", property.name, e)))?;
        out.push(tag(&property.name, kind, struct_name, change.index, value));
    }
    Ok(out)
}

fn tag(
    name: &str,
    kind: PropertyType,
    struct_name: Option<String>,
    index: usize,
    value: Pv,
) -> Property {
    Property {
        name: name.to_string(),
        kind,
        struct_name,
        array_index: index as u32,
        offset: 0,
        value_offset: 0,
        size: 0,
        tag_size: 0,
        value,
        reading: Reading::Declared,
    }
}

type Converted = (PropertyType, Option<String>, Pv);

/// Whether a struct is stored as bytes (`UStructProperty::SerializeItem`).
fn is_binary(layout: &Layout) -> bool {
    ["color", "vector", "rotator"]
        .iter()
        .any(|n| layout.name().eq_ignore_ascii_case(n))
}

/// A struct's members as tagged properties: all of them, each element, as
/// `SerializeTaggedProperties` with no defaults to leave any out.
fn members(
    layout: &Layout,
    slots: &[Value],
    object: &mut dyn FnMut(&ObjectPath) -> Result<ObjectRef>,
) -> Result<Vec<Property>> {
    let mut out = Vec::new();
    for (i, property) in layout.properties().iter().enumerate() {
        if !property.is_stored() {
            continue;
        }
        for index in 0..property.array_dim {
            let Some(value) = layout.slot(i, index).and_then(|slot| slots.get(slot)) else {
                bail!("{} isn't in the struct's value", property.name);
            };
            let (kind, struct_name, value) = convert(&property.ty, value, object)
                .map_err(|e| crate::CompileError::new(format!("{}: {}", property.name, e)))?;
            out.push(tag(&property.name, kind, struct_name, index, value));
        }
    }
    Ok(out)
}

fn convert(
    ty: &Type,
    value: &Value,
    object: &mut dyn FnMut(&ObjectPath) -> Result<ObjectRef>,
) -> Result<Converted> {
    let mut reference = |o: &Option<ObjectPath>| match o {
        Some(path) => object(path),
        None => Ok(ObjectRef::Null),
    };
    Ok(match (ty, value) {
        (Type::Byte(_), Value::Byte(b)) => (PropertyType::Byte, None, Pv::Byte(*b)),
        (Type::Int, Value::Int(i)) => (PropertyType::Int, None, Pv::Int(*i)),
        (Type::Bool, Value::Bool(b)) => (PropertyType::Bool, None, Pv::Bool(*b)),
        (Type::Float, Value::Float(f)) => (PropertyType::Float, None, Pv::Float(*f)),
        (Type::Name, Value::Name(n)) => (PropertyType::Name, None, Pv::Name(n.clone())),
        (Type::Str, Value::Str(s)) => (PropertyType::Str, None, Pv::Str(s.clone())),
        // A class's tag has the object property's type (`UClassProperty`
        // is a `UObjectProperty`, and its ID is its class's name's).
        (Type::Object { .. }, Value::Object(o)) => {
            (PropertyType::Object, None, Pv::Object(reference(o)?))
        }
        (
            Type::Delegate,
            Value::Delegate {
                object: o,
                function,
            },
        ) => (
            PropertyType::Delegate,
            None,
            Pv::Delegate {
                object: reference(o)?,
                function: function.clone(),
            },
        ),
        (Type::Struct(layout), Value::Struct(slots)) => {
            let member = |name: &str| {
                layout
                    .find(name)
                    .and_then(|i| layout.slot(i, 0))
                    .and_then(|slot| slots.get(slot))
            };
            let bad = || crate::CompileError::new(format!("a {} that isn't whole", layout.name()));
            let byte = |name| match member(name) {
                Some(Value::Byte(b)) => Ok(*b),
                _ => Err(bad()),
            };
            let float = |name| match member(name) {
                Some(Value::Float(f)) => Ok(*f),
                _ => Err(bad()),
            };
            let int = |name| match member(name) {
                Some(Value::Int(i)) => Ok(*i),
                _ => Err(bad()),
            };
            let value = match layout.name().to_ascii_lowercase().as_str() {
                "color" => Pv::Color {
                    r: byte("R")?,
                    g: byte("G")?,
                    b: byte("B")?,
                    a: byte("A")?,
                },
                "vector" => Pv::Vector {
                    x: float("X")?,
                    y: float("Y")?,
                    z: float("Z")?,
                },
                "rotator" => Pv::Rotator {
                    pitch: int("Pitch")?,
                    yaw: int("Yaw")?,
                    roll: int("Roll")?,
                },
                _ => Pv::Struct(members(layout, slots, object)?),
            };
            (PropertyType::Struct, Some(layout.name().to_string()), value)
        }
        (Type::Array(inner), Value::Array(elements)) => {
            // Structs stored as tagged properties are an array of lists.
            if let Type::Struct(layout) = &**inner {
                if !is_binary(layout) {
                    let mut lists = Vec::new();
                    for element in elements {
                        let Value::Struct(slots) = element else {
                            bail!("an element that isn't known");
                        };
                        lists.push(members(layout, slots, object)?);
                    }
                    return Ok((PropertyType::Array, None, Pv::StructArray(lists)));
                }
            }
            let mut list = Vec::new();
            for element in elements {
                let (_, _, value) = convert(inner, element, object)?;
                list.push(value);
            }
            (PropertyType::Array, None, Pv::List(list))
        }
        other => bail!("a value of a type that isn't written yet: {other:?}"),
    })
}

/// Maps the names and objects of tags: the indexes they are written with.
/// `name` gives a name's index, `object` an object's reference; both are
/// called once for each the engine's archive finds, including the `None`
/// that ends each list.
pub(crate) fn map_tags(
    tags: &[Property],
    name: &mut dyn FnMut(&str) -> i32,
    object: &mut dyn FnMut(ObjectRef) -> ObjectRef,
) -> Vec<Property> {
    let mut out = Vec::with_capacity(tags.len());
    for p in tags {
        name(&p.name);
        if let Some(s) = &p.struct_name {
            name(s);
        }
        let mut p = p.clone();
        p.value = map_value(&p.value, name, object);
        out.push(p);
    }
    name("None");
    out
}

fn map_value(
    value: &Pv,
    name: &mut dyn FnMut(&str) -> i32,
    object: &mut dyn FnMut(ObjectRef) -> ObjectRef,
) -> Pv {
    match value {
        Pv::Object(o) => Pv::Object(object(*o)),
        Pv::Name(n) => {
            name(n);
            value.clone()
        }
        Pv::Delegate {
            object: o,
            function,
        } => {
            let o = object(*o);
            name(function);
            Pv::Delegate {
                object: o,
                function: function.clone(),
            }
        }
        Pv::Struct(members) => Pv::Struct(map_tags(members, name, object)),
        Pv::StructArray(elements) => {
            Pv::StructArray(elements.iter().map(|e| map_tags(e, name, object)).collect())
        }
        Pv::List(elements) => Pv::List(
            elements
                .iter()
                .map(|e| map_value(e, name, object))
                .collect(),
        ),
        other => other.clone(),
    }
}

struct Indexes(HashMap<String, i32>);

impl Names for Indexes {
    fn index(&mut self, name: &str) -> usagi_pkg::Result<i32> {
        self.0
            .get(&name.to_lowercase())
            .copied()
            .ok_or_else(|| usagi_pkg::Error::Unwritable(format!("the name {name:?} wasn't mapped")))
    }
}

/// The tags as the package is written: through `hooks`, which count what
/// they refer to or move it to another place in the tables.
pub(crate) fn serialize(
    defaults: &DefaultTags,
    hooks: Option<&Arc<dyn SaveHooks>>,
) -> usagi_pkg::Result<Vec<u8>> {
    let mut indexes = HashMap::new();
    let mapped = map_tags(
        &defaults.tags,
        &mut |name| {
            let key = name.to_lowercase();
            let old = defaults.names[&key];
            let new = hooks.map_or(old, |h| h.name(old));
            indexes.insert(key, new.0);
            new.0
        },
        &mut |o| hooks.map_or(o, |h| h.object(o)),
    );
    usagi_pkg::write_properties(&mapped, &mut Indexes(indexes))
}

/// [`Resolver::loaded_named`] without the global object array: the objects
/// of the packages loaded so far, the newest package first (a package named
/// `Package.Name` earlier, as a value or by the code, is loaded, as UCC loads
/// it), and in a package the last export first. One of the class given, if
/// any, else the first of the name.
pub(crate) fn loaded_named_by_load_order(
    packages: &usagi_pkg::Packages,
    class: Option<&str>,
    name: &str,
) -> Option<String> {
    loaded_named_in(
        &packages.load_order(),
        &mut |p| packages.get(p),
        class,
        name,
    )
}

/// [`loaded_named_by_load_order`] with the packages loaded in `order`, each
/// got by `get`.
pub(crate) fn loaded_named_in(
    order: &[String],
    get: &mut dyn FnMut(&str) -> Option<Arc<usagi_pkg::Package>>,
    class: Option<&str>,
    name: &str,
) -> Option<String> {
    let mut other = None;
    for package in order.iter().rev() {
        let Some(loaded) = get(package) else {
            continue;
        };
        for (i, export) in loaded.exports().iter().enumerate().rev() {
            if !loaded.name(export.object_name).eq_ignore_ascii_case(name) {
                continue;
            }
            // A class's class is `Core.Class`, written as no class.
            let class_name = match export.class {
                ObjectRef::Null => "class".to_string(),
                of => loaded
                    .full_path(of)
                    .map(|p| p.rsplit('.').next().unwrap_or_default().to_lowercase())
                    .unwrap_or_default(),
            };
            if class_name == "package" {
                continue;
            }
            let Some(full) = loaded.full_path(ObjectRef::Export(i)) else {
                continue;
            };
            if class.is_none_or(|c| c.eq_ignore_ascii_case(&class_name)) {
                return Some(full);
            }
            other.get_or_insert(full);
        }
    }
    other
}
