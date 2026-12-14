//! The compiled packages the code is compiled against.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use usagi_pkg::{Const, Decl, Enum, ObjectRef, Packages, Scope, StructRef, Type};

use crate::types::{Cls, Kind, Ty};
use crate::{Result, bail};

/// `CPF_PropagateToArrayInner` (`Core/Inc/UnObjBas.h`): `CPF_ExportObject`,
/// `CPF_Localized`, `CPF_EditConst`, `CPF_Cache`, `CPF_EditInline`,
/// `CPF_EditInlineUse` and `CPF_EditInlineNotify`.
const PROPAGATE_TO_ARRAY_INNER: u32 =
    0x0000_0008 | 0x0000_8000 | 0x0002_0000 | 0x0100_0000 | 0x0400_0000 | 0x1000_0000 | 0x4000_0000;

/// How far up a chain of superclasses to look, in case of a loop.
const MAX_CHAIN: usize = 64;

/// The build of UCC whose code the compiler writes, where builds differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Target {
    /// UT2004's last build from Epic, and the engines made from it.
    #[default]
    Ucc3369,
    /// OldUnreal's patch: `foreach` through an object context skips the
    /// whole loop when an object it goes through is `None` (see
    /// `docs/COMPILER.md`).
    Ucc3374,
}

/// What a function body is compiled against: the game's compiled packages,
/// which declare the classes, their variables and functions; and the build
/// of UCC whose code it writes.
pub struct Env {
    pub packages: Arc<Packages>,
    pub target: Target,
    cache: Arc<EnvCache>,
    /// Packages every class sees, besides those its package imports: with
    /// `FindObject( ANY_PACKAGE, ... )` UCC finds any loaded package's.
    visible: Vec<String>,
    /// UCC's object table (`path|class`, lowercase) by position, when it's
    /// known: the object made last is the one a search by name finds.
    recency: Arc<HashMap<String, usize>>,
}

/// What an [`Env`] works out about packages, which other `Env`s of the
/// same packages and visible packages can share (see [`Env::with_cache`]).
/// Each entry is for the package it was worked out from, and is worked out
/// again for a package that has replaced it.
#[derive(Default)]
pub struct EnvCache {
    /// Each package's constants, enums and structs, by their outer and
    /// lowercase name; by lowercase package name.
    members: RwLock<
        HashMap<
            String,
            (
                Arc<usagi_pkg::Package>,
                Arc<HashMap<(usize, String), usize>>,
            ),
        >,
    >,
    /// The packages each package's classes see, by lowercase package name.
    visible: RwLock<HashMap<String, (Arc<usagi_pkg::Package>, Arc<Vec<String>>)>>,
}

impl EnvCache {
    fn get<V: Clone>(
        map: &RwLock<HashMap<String, (Arc<usagi_pkg::Package>, V)>>,
        package: &Arc<usagi_pkg::Package>,
        make: impl FnOnce() -> V,
    ) -> V {
        let key = package.name.to_ascii_lowercase();
        if let Some((of, value)) = map.read().expect("lock").get(&key)
            && Arc::ptr_eq(of, package)
        {
            return value.clone();
        }
        let value = make();
        map.write()
            .expect("lock")
            .insert(key, (Arc::clone(package), value.clone()));
        value
    }
}

impl Env {
    pub fn new(packages: Arc<Packages>) -> Env {
        Env {
            packages,
            target: Target::default(),
            cache: Arc::default(),
            visible: Vec::new(),
            recency: Arc::default(),
        }
    }

    /// The same, sharing what it works out with the other `Env`s of this
    /// cache, which must have the same visible packages.
    pub fn with_cache(mut self, cache: Arc<EnvCache>) -> Env {
        self.cache = cache;
        self
    }

    /// Writes the code `target` writes.
    pub fn with_target(mut self, target: Target) -> Env {
        self.target = target;
        self
    }

    /// Which of same-named objects a search finds, from UCC's object table.
    pub fn with_recency(mut self, recency: Arc<HashMap<String, usize>>) -> Env {
        self.recency = recency;
        self
    }

    /// An environment where the classes of `visible` can be named from any
    /// class (the packages a package being built was given to compile
    /// against).
    pub fn with_visible(packages: Arc<Packages>, visible: Vec<String>) -> Env {
        Env {
            visible,
            ..Env::new(packages)
        }
    }

    /// The class at `path` (`Engine.Actor`).
    pub fn class(&self, path: &str) -> Result<Scope> {
        match self.packages.class_scope(path) {
            Some(scope) => Ok(scope),
            None => bail!("can't find class '{path}'"),
        }
    }

    /// A class or struct's superclass; `None` for the root, or if it can't
    /// be read.
    pub fn superclass(&self, scope: &Scope) -> Option<Scope> {
        self.packages.superclass(scope).flatten()
    }

    /// The class `class` is declared `within` (its `ClassWithin`), unless
    /// that is `Object`, which every class is within.
    pub fn within(&self, class: &Scope) -> Option<Scope> {
        let (record, _) = class.package.class(class.export).ok()?;
        let within = record.within.filter(|w| *w != ObjectRef::Null)?;
        let path = class.package.full_path(within)?;
        if path.eq_ignore_ascii_case("core.object") {
            return None;
        }
        self.packages.class_scope(&path)
    }

    /// Whether `class` is `parent` or extends it (`UStruct::IsChildOf`).
    pub fn is_child_of(&self, class: &Scope, parent: &Scope) -> bool {
        let mut current = Some(class.clone());
        for _ in 0..MAX_CHAIN {
            let Some(scope) = current else {
                return false;
            };
            if scope == *parent {
                return true;
            }
            current = self.superclass(&scope);
        }
        false
    }

    /// The path of a class, struct, function or property's owner
    /// (`Engine.Actor`).
    pub fn path(&self, scope: &Scope) -> String {
        scope
            .package
            .full_path(ObjectRef::Export(scope.export))
            .expect("an export has a path")
    }

    /// The name of a class or struct.
    pub fn name(&self, scope: &Scope) -> String {
        let export = &scope.package.exports()[scope.export];
        scope.package.name(export.object_name).to_string()
    }

    /// The names of an enum's values, in order.
    pub fn enum_names(&self, scope: &Scope) -> Result<Vec<String>> {
        let package = &scope.package;
        let start = match package.native_start(scope.export) {
            Ok(start) => start,
            Err(e) => bail!("can't read an enum: {e}"),
        };
        match package.read_native::<Enum>(scope.export, start) {
            Ok((value, _)) => Ok(value
                .names
                .iter()
                .map(|n| {
                    package
                        .name(usize::try_from(n.0).unwrap_or_default())
                        .to_string()
                })
                .collect()),
            Err(e) => bail!("can't read an enum: {e}"),
        }
    }

    /// The type of an object of class `class`.
    pub fn object_of(&self, class: Scope) -> Ty {
        Ty {
            class: Some(Cls::Script(class)),
            ..Ty::of(Kind::Object)
        }
    }

    /// The type of a property's declaration (`FPropertyBase(UProperty*)`).
    pub fn ty_of(&self, decl: &Decl) -> Result<Ty> {
        let mut ty = self.ty_of_type(&decl.ty)?;
        ty.array_dim = match decl.ty {
            Type::Array(_) => 0,
            _ => decl.array_dim,
        };
        // A dynamic array's element keeps only some of the flags
        // (`CPF_PropagateToArrayInner`), and that's what a token has.
        ty.flags = match decl.ty {
            Type::Array(_) => decl.flags & PROPAGATE_TO_ARRAY_INNER,
            _ => decl.flags,
        };
        Ok(ty)
    }

    fn ty_of_type(&self, ty: &Type) -> Result<Ty> {
        Ok(match ty {
            Type::Byte(enumeration) => Ty {
                enumeration: enumeration.clone(),
                ..Ty::of(Kind::Byte)
            },
            Type::Int => Ty::of(Kind::Int),
            Type::Bool => Ty::of(Kind::Bool),
            Type::Float => Ty::of(Kind::Float),
            Type::Name => Ty::of(Kind::Name),
            Type::Str => Ty::of(Kind::Str),
            Type::Pointer => Ty::of(Kind::Pointer),
            Type::Object { class, meta_class } => Ty {
                class: class.as_deref().map(|c| self.cls(c)).transpose()?,
                // A meta class declared in C++ alone has no scope: any.
                meta: match meta_class.as_deref().map(|c| self.cls(c)).transpose()? {
                    Some(Cls::Script(scope)) => Some(scope),
                    _ => None,
                },
                ..Ty::of(Kind::Object)
            },
            Type::Struct(_, Some(structure)) => Ty {
                structure: Some(structure.clone()),
                ..Ty::of(Kind::Struct)
            },
            Type::Array(inner) | Type::FixedArray(inner, _) => self.ty_of_type(inner)?,
            Type::Struct(name, None) => bail!("can't find struct '{name}'"),
            Type::Delegate => Ty::of(Kind::Delegate),
            Type::Map | Type::Unknown => {
                bail!("can't compile with a {ty:?} yet")
            }
        })
    }

    /// The name of a struct.
    pub fn struct_name(&self, structure: &StructRef) -> String {
        match structure {
            StructRef::Script(scope) => self.name(scope),
            StructRef::Native(native) => native
                .path
                .rsplit('.')
                .next()
                .unwrap_or_default()
                .to_string(),
        }
    }

    /// Whether `structure` is `parent` or extends it.
    pub fn struct_is_child_of(&self, structure: &StructRef, parent: &StructRef) -> bool {
        match (structure, parent) {
            (StructRef::Script(a), StructRef::Script(b)) => self.is_child_of(a, b),
            _ => structure == parent,
        }
    }
}

/// A field that a name can refer to (`UField`): so far a property or a
/// function.
pub enum Field {
    /// A property, and the class that declares it.
    Property(Scope, Arc<Decl>),
    Function(Arc<usagi_pkg::FunctionDecl>),
    /// A constant (`const X = 5;`): its value as source text.
    Const(String),
    /// An enum, by its export.
    Enum(Scope),
    /// A struct, by its export.
    Struct(Scope),
}

impl Env {
    /// The field named `name` in `class` or its superclasses, nearest class
    /// first (`FindField`).
    /// An enum or struct named `name`, in `class` or the classes it extends:
    /// a variable of the same name doesn't hide it (`var Color Color`).
    pub fn find_type_field(&self, class: &Scope, name: &str) -> Result<Option<Field>> {
        let mut current = Some(class.clone());
        for _ in 0..MAX_CHAIN {
            let Some(scope) = current else {
                return Ok(None);
            };
            if let Some(export) = self.member(&scope, name) {
                let found = Scope {
                    package: Arc::clone(&scope.package),
                    export,
                };
                match scope.package.class_name(&scope.package.exports()[export]) {
                    "Enum" => return Ok(Some(Field::Enum(found))),
                    "Struct" => return Ok(Some(Field::Struct(found))),
                    _ => {}
                }
            }
            current = self.superclass(&scope);
        }
        Ok(None)
    }

    pub fn find_field(&self, class: &Scope, name: &str) -> Result<Option<Field>> {
        let mut current = Some(class.clone());
        for _ in 0..MAX_CHAIN {
            let Some(scope) = current else {
                return Ok(None);
            };
            let Some(properties) = self.packages.own_properties(&scope) else {
                bail!("can't read the variables of '{}'", self.path(&scope));
            };
            if let Some(decl) = properties
                .iter()
                .find(|d| d.name.eq_ignore_ascii_case(name))
            {
                return Ok(Some(Field::Property(scope, Arc::clone(decl))));
            }
            let Some(functions) = self.packages.own_functions(&scope) else {
                bail!("can't read the functions of '{}'", self.path(&scope));
            };
            if let Some(function) = functions.iter().find(|f| f.name.eq_ignore_ascii_case(name)) {
                return Ok(Some(Field::Function(Arc::clone(function))));
            }
            if let Some(export) = self.member(&scope, name) {
                let found = Scope {
                    package: Arc::clone(&scope.package),
                    export,
                };
                match scope.package.class_name(&scope.package.exports()[export]) {
                    "Const" => {
                        let (value, _) = self.read::<Const>(&found)?;
                        return Ok(Some(Field::Const(value.value.text())));
                    }
                    "Enum" => return Ok(Some(Field::Enum(found))),
                    _ => return Ok(Some(Field::Struct(found))),
                }
            }
            current = self.superclass(&scope);
        }
        Ok(None)
    }
}

impl Env {
    /// Every overload of the operator `symbol` that `class` can use: its
    /// own, then its superclasses', nearest first, in the order they're
    /// declared (UCC's lookup of the nest's classes).
    pub fn operators(
        &self,
        class: &Scope,
        symbol: &str,
    ) -> Result<Vec<Arc<usagi_pkg::FunctionDecl>>> {
        match self.packages.find_functions(class, symbol) {
            Some(functions) => Ok(functions),
            None => bail!("can't read the functions of '{}'", self.path(class)),
        }
    }

    /// The class named `name` (`FindObject<UClass>( ANY_PACKAGE, ... )`),
    /// found in `from`'s package and the packages it imports from.
    pub fn find_class_by_name(&self, from: &Scope, name: &str) -> Result<Scope> {
        let name = name.rsplit('.').next().unwrap_or(name);
        let found: Vec<(String, Scope)> = self
            .visible_packages(from)
            .iter()
            .filter_map(|package| {
                let scope = self.packages.class_scope(&format!("{package}.{name}"))?;
                Some((package.clone(), scope))
            })
            .collect();
        match self.latest(found) {
            Some(scope) => Ok(scope),
            None => bail!("Class '{name}' not found"),
        }
    }

    /// Of the same name in several packages, the one `FindObject( ANY_PACKAGE,
    /// ...)` finds: the newest object in its hash chain, which is the one
    /// of the package loaded last. A package loads after those it
    /// imports, so that is the one that imports the rest, or else the
    /// first.
    fn latest<T>(&self, mut found: Vec<(String, T)>) -> Option<T> {
        let names: Vec<String> = found.iter().map(|(p, _)| p.clone()).collect();
        let imports_the_rest = |package: &str| {
            let Some(package) = self.packages.get(package) else {
                return false;
            };
            let imported = self.visible_packages_of(&package);
            names.iter().all(|n| {
                n.eq_ignore_ascii_case(&package.name)
                    || imported.iter().any(|i| i.eq_ignore_ascii_case(n))
            })
        };
        let index = names.iter().position(|n| imports_the_rest(n)).unwrap_or(0);
        if found.is_empty() {
            return None;
        }
        Some(found.swap_remove(index).1)
    }

    /// `find_class_by_name`, where the classes the engine declares in C++
    /// alone are allowed.
    pub fn find_cls_by_name(&self, from: &Scope, name: &str) -> Result<Cls> {
        let name = name.rsplit('.').next().unwrap_or(name);
        let found: Vec<(String, Cls)> = self
            .visible_packages(from)
            .iter()
            .filter_map(|package| {
                let class = self.cls(&format!("{package}.{name}")).ok()?;
                Some((package.clone(), class))
            })
            .collect();
        match self.latest(found) {
            Some(class) => Ok(class),
            None => bail!("Class '{name}' not found"),
        }
    }

    /// The type of an object of class `class`.
    pub fn object_of_cls(&self, class: Cls) -> Ty {
        Ty {
            class: Some(class),
            ..Ty::of(Kind::Object)
        }
    }

    /// The class at `path`, where `Core.Class` and the classes the engine
    /// declares in C++ alone are allowed.
    pub fn cls(&self, path: &str) -> Result<Cls> {
        if path.eq_ignore_ascii_case("core.class") {
            return Ok(Cls::Class);
        }
        match self.packages.find_class(path) {
            Some(StructRef::Script(scope)) => Ok(Cls::Script(scope)),
            Some(StructRef::Native(native)) => Ok(Cls::Native(native)),
            None => bail!("can't find class '{path}'"),
        }
    }

    /// The path of a class (`Engine.Actor`).
    pub fn cls_path(&self, class: &Cls) -> String {
        match class {
            Cls::Class => "Core.Class".to_string(),
            Cls::Script(scope) => self.path(scope),
            Cls::Native(native) => native.path.to_string(),
        }
    }

    /// A class's superclass. `Core.Class` extends `Core.Object`, through
    /// classes the packages don't export, which this skips.
    pub fn cls_superclass(&self, class: &Cls) -> Option<Cls> {
        match class {
            Cls::Class => self.cls("Core.Object").ok(),
            Cls::Script(scope) => self.superclass(scope).map(Cls::Script),
            Cls::Native(native) => native.superclass.and_then(|path| self.cls(path).ok()),
        }
    }

    /// Whether `class` is `parent` or extends it.
    pub fn cls_is_child_of(&self, class: &Cls, parent: &Cls) -> bool {
        let mut current = Some(class.clone());
        for _ in 0..MAX_CHAIN {
            let Some(class) = current else {
                return false;
            };
            if class == *parent {
                return true;
            }
            current = self.cls_superclass(&class);
        }
        false
    }
}

/// The kinds of export a class has that aren't properties or functions.
const MEMBER_CLASSES: [&str; 3] = ["Const", "Enum", "Struct"];

impl Env {
    /// Reads the native data of an export.
    pub fn read<T: usagi_pkg::archive::Serialize>(&self, scope: &Scope) -> Result<(T, usize)> {
        let package = &scope.package;
        let start = match package.native_start(scope.export) {
            Ok(start) => start,
            Err(e) => bail!("can't read '{}': {e}", self.path(scope)),
        };
        match package.read_native::<T>(scope.export, start) {
            Ok(value) => Ok(value),
            Err(e) => bail!("can't read '{}': {e}", self.path(scope)),
        }
    }

    /// The export of the constant, enum or struct called `name` that
    /// `class` declares itself.
    fn member(&self, class: &Scope, name: &str) -> Option<usize> {
        let index = self.members(&class.package);
        index
            .get(&(class.export, name.to_ascii_lowercase()))
            .copied()
    }

    /// The constants, enums and structs of every class in a package, by the
    /// class's export and their names in lowercase.
    fn members(&self, package: &Arc<usagi_pkg::Package>) -> Arc<HashMap<(usize, String), usize>> {
        EnvCache::get(&self.cache.members, package, || self.read_members(package))
    }

    fn read_members(
        &self,
        package: &Arc<usagi_pkg::Package>,
    ) -> Arc<HashMap<(usize, String), usize>> {
        let mut index = HashMap::new();
        for (i, export) in package.exports().iter().enumerate() {
            if let ObjectRef::Export(outer) = export.outer {
                if MEMBER_CLASSES.contains(&package.class_name(export)) {
                    index.insert(
                        (outer, package.name(export.object_name).to_ascii_lowercase()),
                        i,
                    );
                }
            }
        }
        Arc::new(index)
    }

    /// The enum called `name` (`FindObject<UEnum>( ANY_PACKAGE, ... )`),
    /// in `from`'s package and the packages it imports from.
    pub fn find_enum_by_name(&self, from: &Scope, name: &str) -> Option<Scope> {
        let name = name.to_ascii_lowercase();
        for package in self.visible_packages(from).iter() {
            let Some(package) = self.packages.get(package) else {
                continue;
            };
            let members = self.members(&package);
            let mut found: Vec<usize> = members
                .iter()
                .filter(|((_, member), export)| {
                    *member == name && package.class_name(&package.exports()[**export]) == "Enum"
                })
                .map(|(_, &export)| export)
                .collect();
            found.sort_unstable();
            if self.recency.is_empty() {
                // Without UCC's table: the package being compiled made its
                // objects in the order of its exports, so the last is the
                // newest; another package's order isn't known.
                let own = package.name.eq_ignore_ascii_case(&from.package.name);
                let chosen = if own { found.last() } else { found.first() };
                if let Some(&export) = chosen {
                    return Some(Scope { package, export });
                }
                continue;
            }
            // The object made last (hash chains list it first); one UCC's
            // table doesn't have is this package's own, so newer.
            let made = |export: usize| -> (usize, usize) {
                let path = package
                    .full_path(ObjectRef::Export(export))
                    .unwrap_or_default()
                    .to_lowercase();
                let at = self.recency.get(&format!("{path}|enum")).copied();
                (at.unwrap_or(usize::MAX), export)
            };
            if let Some(&export) = found.iter().max_by_key(|&&e| made(e)) {
                return Some(Scope { package, export });
            }
        }
        None
    }

    /// The properties of a struct, its superclass's after its own.
    pub fn struct_members(&self, structure: &StructRef) -> Option<Vec<Arc<Decl>>> {
        self.packages.struct_properties_in(structure)
    }

    /// The packages a class's code can refer to: its own, and those its
    /// package imports from.
    fn visible_packages(&self, from: &Scope) -> Arc<Vec<String>> {
        self.visible_packages_of(&from.package)
    }

    fn visible_packages_of(&self, package: &Arc<usagi_pkg::Package>) -> Arc<Vec<String>> {
        EnvCache::get(&self.cache.visible, package, || {
            Arc::new(self.read_visible_packages(package))
        })
    }

    fn read_visible_packages(&self, package: &Arc<usagi_pkg::Package>) -> Vec<String> {
        let mut packages = vec![package.name.clone()];
        for n in &self.visible {
            if !packages.iter().any(|p| p.eq_ignore_ascii_case(n)) {
                packages.push(n.clone());
            }
        }
        for import in package.imports() {
            if import.outer == ObjectRef::Null {
                let n = package.name(import.object_name).to_string();
                if !packages.iter().any(|p| p.eq_ignore_ascii_case(&n)) {
                    packages.push(n);
                }
            }
        }
        packages
    }
}

/// `PROPERTY_ALIGNMENT`.
const ALIGNMENT: usize = 4;

fn align(offset: usize, to: usize) -> usize {
    offset.div_ceil(to) * to
}

impl Env {
    /// The size of a struct in memory (`UStruct::PropertiesSize`): its
    /// superclass's, then each property at its offset, as
    /// `UProperty::Link` places them.
    pub fn struct_size(&self, structure: &Scope) -> Result<usize> {
        let start = match self.superclass(structure) {
            Some(parent) => self.struct_size(&parent)?,
            None => 0,
        };
        let Some(properties) = self.packages.own_properties(structure) else {
            bail!("can't read the members of '{}'", self.path(structure));
        };
        let mut items = Vec::new();
        for property in properties {
            let dim = usize::try_from(property.array_dim.max(1)).unwrap_or(1);
            items.push(match &property.ty {
                Type::Byte(_) => LayoutItem::new(1, 1, dim),
                Type::Int | Type::Float | Type::Name | Type::Object { .. } | Type::Pointer => {
                    LayoutItem::new(4, 4, dim)
                }
                Type::Bool => LayoutItem::bool(dim),
                Type::Delegate => LayoutItem::new(8, 4, dim),
                Type::Str | Type::Array(_) | Type::Map => LayoutItem::new(12, ALIGNMENT, dim),
                Type::FixedArray(..) | Type::Unknown => {
                    bail!("can't size a member of '{}'", self.path(structure))
                }
                Type::Struct(_, Some(StructRef::Script(inner))) => {
                    LayoutItem::of_struct(self.struct_size(inner)?, dim)
                }
                Type::Struct(..) => bail!("can't size a native struct"),
            });
        }
        Ok(layout_size(start, &items))
    }
}

/// A property as `UProperty::Link` places it: one element's size and
/// alignment, how many elements, and whether it's a bool (which shares
/// a word with the bools before it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayoutItem {
    pub element: usize,
    pub alignment: usize,
    pub dim: usize,
    pub is_bool: bool,
}

impl LayoutItem {
    pub fn new(element: usize, alignment: usize, dim: usize) -> LayoutItem {
        LayoutItem {
            element,
            alignment,
            dim,
            is_bool: false,
        }
    }

    pub fn bool(dim: usize) -> LayoutItem {
        LayoutItem {
            element: 4,
            alignment: 4,
            dim,
            is_bool: true,
        }
    }

    /// A struct member of the struct size `size`.
    pub fn of_struct(size: usize, dim: usize) -> LayoutItem {
        let alignment = if size == 2 {
            2
        } else if size >= 4 {
            4
        } else {
            1
        };
        LayoutItem::new(size, alignment, dim)
    }
}

/// The size of a struct whose superclass is `start` bytes, once `items` are
/// placed after it.
pub fn layout_size(start: usize, items: &[LayoutItem]) -> usize {
    let mut size = align(start, 4);
    // The offset and mask of the last bool, which the next may share.
    let mut last_bool: Option<(usize, u32)> = None;
    for item in items {
        let offset = match (item.is_bool, last_bool) {
            (true, Some((offset, mask))) if mask.checked_shl(1).is_some_and(|m| m != 0) => {
                last_bool = Some((offset, mask << 1));
                offset
            }
            (true, _) => {
                let offset = align(size, 4);
                last_bool = Some((offset, 1));
                offset
            }
            (false, _) => {
                last_bool = None;
                align(size, item.alignment)
            }
        };
        size = offset + item.element * item.dim;
    }
    align(size, 4)
}
