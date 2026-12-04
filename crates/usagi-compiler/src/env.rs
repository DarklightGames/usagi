//! The compiled packages the code is compiled against.

use std::sync::Arc;

use usagi_pkg::{Decl, Enum, ObjectRef, Packages, Scope, StructRef, Type};

use crate::types::{Cls, Kind, Ty};
use crate::{Result, bail};

/// How far up a chain of superclasses to look, in case of a loop.
const MAX_CHAIN: usize = 64;

/// What a function body is compiled against: the game's compiled packages,
/// which declare the classes, their variables and functions.
pub struct Env {
    pub packages: Arc<Packages>,
}

impl Env {
    pub fn new(packages: Arc<Packages>) -> Env {
        Env { packages }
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
        ty.flags = decl.flags;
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
                meta: meta_class.as_deref().map(|c| self.class(c)).transpose()?,
                ..Ty::of(Kind::Object)
            },
            Type::Struct(_, Some(structure)) => Ty {
                structure: Some(structure.clone()),
                ..Ty::of(Kind::Struct)
            },
            Type::Array(inner) | Type::FixedArray(inner, _) => self.ty_of_type(inner)?,
            Type::Struct(name, None) => bail!("can't find struct '{name}'"),
            Type::Delegate | Type::Map | Type::Unknown => {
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
}

impl Env {
    /// The field named `name` in `class` or its superclasses, nearest class
    /// first (`FindField`).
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
    /// found in the packages of `class`'s dependencies.
    pub fn find_class_by_name(&self, from: &Scope, name: &str) -> Result<Scope> {
        let name = name.rsplit('.').next().unwrap_or(name);
        let package = &from.package;
        // The class's own package, then the packages it imports from.
        let mut packages = vec![package.name.clone()];
        for import in package.imports() {
            if import.outer == ObjectRef::Null {
                let n = package.name(import.object_name).to_string();
                if !packages.iter().any(|p| p.eq_ignore_ascii_case(&n)) {
                    packages.push(n);
                }
            }
        }
        for package in packages {
            if let Some(scope) = self.packages.class_scope(&format!("{package}.{name}")) {
                return Ok(scope);
            }
        }
        bail!("Class '{name}' not found")
    }
}

impl Env {
    /// The class at `path`, where `Core.Class` is allowed.
    pub fn cls(&self, path: &str) -> Result<Cls> {
        if path.eq_ignore_ascii_case("core.class") {
            Ok(Cls::Class)
        } else {
            self.class(path).map(Cls::Script)
        }
    }

    /// A class's superclass. `Core.Class` extends `Core.Object`, through
    /// classes the packages don't export, which this skips.
    pub fn cls_superclass(&self, class: &Cls) -> Option<Cls> {
        match class {
            Cls::Class => self.class("Core.Object").ok().map(Cls::Script),
            Cls::Script(scope) => self.superclass(scope).map(Cls::Script),
        }
    }

    /// Whether `class` is `parent` or extends it.
    pub fn cls_is_child_of(&self, class: &Cls, parent: &Cls) -> bool {
        match (class, parent) {
            (Cls::Class, Cls::Class) => true,
            (Cls::Script(c), Cls::Script(p)) => self.is_child_of(c, p),
            (Cls::Class, parent) => self
                .cls_superclass(&Cls::Class)
                .is_some_and(|object| self.cls_is_child_of(&object, parent)),
            (Cls::Script(_), Cls::Class) => false,
        }
    }
}
