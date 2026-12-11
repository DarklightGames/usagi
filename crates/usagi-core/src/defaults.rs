//! Classes' defaults from source: the [`Project`] as a
//! [`ClassSource`], so that [`usagi_runtime::Defaults`] works out a class's
//! defaults from its `defaultproperties` and its parents'. See
//! `docs/DEFAULTS.md`.
//!
//! A class's layout is its variables (and delegates), with their types
//! resolved through the project, then its parent's. Its own defaults are its
//! `defaultproperties`, imported as UCC imports them
//! ([`usagi_runtime::import`]). A parent that isn't in the project comes from
//! a [`ClassLibrary`], a game's packages, if there is one; otherwise its
//! descendants' defaults are unknown.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use usagi_runtime::import::{Applied, DefaultProperties, Found, Resolve, import_properties};
use usagi_runtime::{
    CPF_CONFIG, CPF_EDIT, CPF_EXPORT_OBJECT, CPF_GLOBAL_CONFIG, CPF_LOCALIZED, CPF_NATIVE,
    CPF_NO_EXPORT, CPF_TRANSIENT, ClassLibrary, ClassSource, Enum, Layout, ObjectPath, Property,
    Type, Values,
};

use crate::ast::{FunctionTypeType, PodType, VarModifier};
use crate::project::{ClassId, Declaration, Lookup, Parent, Project};
use crate::symbols::{Namespace, ScopeKind, SymbolKind, TypeRef};

/// A class property's type: it holds a `Core.Class`.
fn class_type() -> Type {
    Type::Object {
        class: Some("Core.Class".to_string()),
        meta_class: None,
    }
}

/// The library of classes a project's source extends but doesn't have: a
/// game's packages, whose classes are named by their paths (`Engine.Actor`).
pub type Library<'p> = dyn ClassLibrary<Class = String> + Sync + 'p;

/// A class of a project, or of its library, by its path.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ClassRef {
    Source(ClassId),
    Library(String),
}

/// The project's classes as a [`ClassSource`], with `library`'s for the
/// parents it doesn't have. Layouts and parsed `defaultproperties` are kept
/// once worked out.
pub struct SourceClasses<'p> {
    project: &'p Project,
    library: &'p Library<'p>,
    layouts: RwLock<HashMap<ClassId, Option<Arc<Layout>>>>,
    structs: RwLock<HashMap<Declaration, Option<Arc<Layout>>>>,
    parsed: RwLock<HashMap<ClassId, Arc<DefaultProperties>>>,
}

impl<'p> SourceClasses<'p> {
    pub fn new(project: &'p Project, library: &'p Library<'p>) -> SourceClasses<'p> {
        SourceClasses {
            project,
            library,
            layouts: RwLock::new(HashMap::new()),
            structs: RwLock::new(HashMap::new()),
            parsed: RwLock::new(HashMap::new()),
        }
    }

    pub fn project(&self) -> &'p Project {
        self.project
    }

    /// The class's `defaultproperties`, read as UCC reads them.
    pub fn default_properties(&self, class: ClassId) -> Arc<DefaultProperties> {
        if let Some(parsed) = self.parsed.read().expect("lock").get(&class) {
            return Arc::clone(parsed);
        }
        let text = self
            .project
            .table(class)
            .default_properties()
            .map_or("", |(_, text)| text);
        let parsed = Arc::new(DefaultProperties::parse(text));
        self.parsed
            .write()
            .expect("lock")
            .insert(class, Arc::clone(&parsed));
        parsed
    }

    /// Imports the class's own `defaultproperties` (or `only` of them, by
    /// their index) into `values`, which hold what it inherits.
    pub fn import(
        &self,
        class: ClassId,
        values: &mut Values,
        only: Option<&[usize]>,
    ) -> Vec<Applied> {
        let parsed = self.default_properties(class);
        let resolver = Resolver {
            classes: self,
            class,
        };
        let name = self.project.name(class);
        match only {
            None => import_properties(values, &parsed.assignments, name, &resolver),
            Some(only) => {
                let assignments: Vec<_> = only
                    .iter()
                    .map(|&i| parsed.assignments[i].clone())
                    .collect();
                import_properties(values, &assignments, name, &resolver)
            }
        }
    }

    /// Whether the class or a parent in the project has a subobject named
    /// `name` in its `defaultproperties`.
    fn has_subobject(&self, class: ClassId, name: &str) -> bool {
        self.project.chain(class).any(|owner| {
            self.default_properties(owner)
                .subobjects
                .iter()
                .any(|subobject| {
                    subobject
                        .name
                        .as_deref()
                        .is_some_and(|n| n.eq_ignore_ascii_case(name))
                })
        })
    }

    /// The library class the class's chain of parents ends in, if it ends in
    /// one that isn't in the project but is in the library.
    fn library_base(&self, class: ClassId) -> Option<String> {
        let top = self
            .project
            .chain(class)
            .last()
            .expect("a chain has the class");
        match self.project.parent(top) {
            Parent::Missing(name) => self.library.find_class(name),
            _ => None,
        }
    }

    /// The source class's path, `Package.Class`; `None` if its package isn't
    /// known.
    fn class_path(&self, class: ClassId) -> Option<String> {
        let package = self.project.origin(class).package.as_ref()?;
        Some(format!("{}.{}", package, self.project.name(class)))
    }

    /// The class named `name` (or `Package.Class`) as written in `from`, by
    /// its path.
    fn find_class_path(&self, from: ClassId, name: &str) -> Option<String> {
        match self.project.class_from(from, name) {
            Some(class) => self.class_path(class),
            None => self
                .library
                .find_class(name)
                .map(|class| self.library.class_path(&class)),
        }
    }

    fn source_layout(&self, class: ClassId) -> Option<Arc<Layout>> {
        if let Some(layout) = self.layouts.read().expect("lock").get(&class) {
            return layout.clone();
        }
        let layout = self.build_layout(class).map(Arc::new);
        self.layouts
            .write()
            .expect("lock")
            .insert(class, layout.clone());
        layout
    }

    fn build_layout(&self, class: ClassId) -> Option<Layout> {
        let table = self.project.table(class);
        let mut properties = Vec::new();
        for &id in table.scope(crate::symbols::ScopeId::CLASS).symbols() {
            let symbol = table.symbol(id);
            match &symbol.kind {
                SymbolKind::Variable {
                    type_,
                    array_size,
                    size_const,
                    modifiers,
                    category,
                } => {
                    let array_dim = match (array_size, size_const) {
                        (Some(size), _) => *size,
                        (None, Some(name)) => self.find_const(class, name.as_str())?,
                        (None, None) => 1,
                    };
                    let mut property = Property::new(
                        symbol.name.as_str(),
                        usize::try_from(array_dim).ok()?,
                        flags(modifiers),
                        self.resolve(class, type_),
                    );
                    // `var()` is editable, in the class's own category
                    // (`CompileVarDecl` in `Editor/Src/UnScrCom.cpp`).
                    if let Some(category) = category {
                        property.flags |= CPF_EDIT;
                        property.category = Some(match category.as_str() {
                            "" => self.project.name(class).to_string(),
                            category => category.to_string(),
                        });
                    }
                    properties.push(property);
                }
                SymbolKind::Function { types, .. }
                    if types.contains(&FunctionTypeType::Delegate) =>
                {
                    properties.push(Property::new(
                        format!("__{}__Delegate", symbol.name.as_str()),
                        1,
                        0,
                        Type::Delegate,
                    ));
                }
                _ => {}
            }
        }
        let parent = match self.project.parent(class) {
            Parent::Root => None,
            Parent::Class(parent) => Some(self.source_layout(*parent)?),
            Parent::Missing(name) => {
                let parent = self.library.find_class(name)?;
                Some(self.library.layout(&parent)?)
            }
            Parent::Cycle => return None,
        };
        if let Some(parent) = parent {
            properties.extend(parent.properties().iter().cloned());
        }
        Some(Layout::new(self.project.name(class), properties))
    }

    /// The value of the integer const `name`, as `class` sees it.
    fn find_const(&self, class: ClassId, name: &str) -> Option<i64> {
        match self.project.lookup(class, Namespace::Value, name) {
            Lookup::Found(found) => match &self.project.symbol(found).kind {
                SymbolKind::Const {
                    value: crate::symbols::ConstValue::Integer(i),
                } => Some(*i),
                _ => None,
            },
            Lookup::NotFound => None,
            Lookup::Unknown => self.library.find_const(&self.library_base(class)?, name),
        }
    }

    /// A declared type, as `class` sees its names.
    fn resolve(&self, class: ClassId, type_: &TypeRef) -> Type {
        match type_ {
            TypeRef::Pod(pod) => match pod {
                PodType::Byte => Type::Byte(None),
                PodType::Int => Type::Int,
                PodType::Float => Type::Float,
                PodType::String => Type::Str,
                PodType::Name => Type::Name,
                PodType::Bool => Type::Bool,
            },
            TypeRef::Array(inner) => Type::Array(Box::new(self.resolve(class, inner))),
            // `class<...>`, and `class`: a class property, which holds a
            // `Core.Class`.
            TypeRef::Class(_) => class_type(),
            TypeRef::Named(name) if name.eq_ignore_ascii_case("class") => class_type(),
            TypeRef::Named(name) if name.eq_ignore_ascii_case("pointer") => Type::Pointer,
            TypeRef::Named(name) => match self.project.resolve_type(class, name.as_str()) {
                Lookup::Found(found) => self.declared_type(found),
                // Not a struct or enum: a class.
                Lookup::NotFound => Type::OBJECT,
                Lookup::Unknown => self.library_type(class, name.as_str()),
            },
        }
    }

    /// A type the project doesn't know: the library's struct or enum, or a
    /// class.
    fn library_type(&self, class: ClassId, name: &str) -> Type {
        let found = match name.rsplit_once('.') {
            None => self
                .library_base(class)
                .and_then(|base| self.library.find_type(&base, name)),
            Some((owner, name)) => self
                .library
                .find_class(owner)
                .and_then(|owner| self.library.find_type(&owner, name)),
        };
        match found {
            Some(ty) => ty,
            None if self.find_class_path(class, name).is_some() => Type::OBJECT,
            None => Type::Unknown,
        }
    }

    /// The type a struct or enum declaration is.
    fn declared_type(&self, found: Declaration) -> Type {
        let table = self.project.table(found.class);
        match table.symbol(found.symbol).kind {
            SymbolKind::Enum => Type::Byte(Some(Arc::new(Enum {
                name: table.symbol(found.symbol).name.to_string(),
                values: self
                    .project
                    .enum_values(found)
                    .into_iter()
                    .map(|value| table.symbol(value).name.to_string())
                    .collect(),
            }))),
            _ => match self.struct_layout(found) {
                Some(layout) => Type::Struct(layout),
                None => Type::Unknown,
            },
        }
    }

    /// A struct's layout: its members, then those of the struct it extends.
    fn struct_layout(&self, found: Declaration) -> Option<Arc<Layout>> {
        if let Some(layout) = self.structs.read().expect("lock").get(&found) {
            return layout.clone();
        }
        // A struct that contains or extends itself has no layout.
        self.structs.write().expect("lock").insert(found, None);
        let layout = self.build_struct_layout(found).map(Arc::new);
        self.structs
            .write()
            .expect("lock")
            .insert(found, layout.clone());
        layout
    }

    fn build_struct_layout(&self, found: Declaration) -> Option<Layout> {
        let table = self.project.table(found.class);
        let (_, scope) = table
            .scopes()
            .find(|(_, scope)| scope.kind == ScopeKind::Struct(found.symbol))
            .expect("a struct has a scope");
        let mut properties = Vec::new();
        // A struct's scope holds only its members.
        for &id in scope.symbols() {
            let symbol = table.symbol(id);
            let type_ = symbol.kind.type_().expect("a struct member has a type");
            properties.push(Property::new(
                symbol.name.as_str(),
                usize::try_from(symbol.kind.array_size().unwrap_or(1)).ok()?,
                0,
                self.resolve(found.class, type_),
            ));
        }
        if let Some(parent) = table.struct_parent(found.symbol) {
            match self.resolve(found.class, &TypeRef::Named(parent.clone())) {
                Type::Struct(parent) => properties.extend(parent.properties().iter().cloned()),
                _ => return None,
            }
        }
        Some(Layout::new(
            table.symbol(found.symbol).name.as_str(),
            properties,
        ))
    }
}

/// `CPF_` flags from a variable's modifiers.
fn flags(modifiers: &[VarModifier]) -> u32 {
    modifiers.iter().fold(0, |flags, modifier| {
        flags
            | match modifier {
                VarModifier::Config => CPF_CONFIG,
                VarModifier::GlobalConfig => CPF_CONFIG | CPF_GLOBAL_CONFIG,
                VarModifier::Localized => CPF_LOCALIZED,
                VarModifier::Transient => CPF_TRANSIENT,
                VarModifier::Native => CPF_NATIVE,
                VarModifier::NoExport => CPF_NO_EXPORT,
                VarModifier::Export => CPF_EXPORT_OBJECT,
                _ => 0,
            }
    })
}

impl ClassSource for SourceClasses<'_> {
    type Class = ClassRef;

    fn layout(&self, class: &Self::Class) -> Option<Arc<Layout>> {
        match class {
            ClassRef::Source(class) => self.source_layout(*class),
            ClassRef::Library(class) => self.library.layout(class),
        }
    }

    fn parent(&self, class: &Self::Class) -> Option<Option<Self::Class>> {
        match class {
            ClassRef::Source(class) => match self.project.parent(*class) {
                Parent::Root => Some(None),
                Parent::Class(parent) => Some(Some(ClassRef::Source(*parent))),
                Parent::Missing(name) => {
                    Some(Some(ClassRef::Library(self.library.find_class(name)?)))
                }
                Parent::Cycle => None,
            },
            ClassRef::Library(class) => Some(self.library.parent(class)?.map(ClassRef::Library)),
        }
    }

    fn apply(&self, class: &Self::Class, values: &mut Values) -> Option<()> {
        match class {
            ClassRef::Source(class) => {
                self.import(*class, values, None);
                Some(())
            }
            ClassRef::Library(class) => self.library.apply(class, values),
        }
    }
}

/// What a source class's `defaultproperties` find by name.
struct Resolver<'s, 'p> {
    classes: &'s SourceClasses<'p>,
    class: ClassId,
}

impl Resolve for Resolver<'_, '_> {
    fn object(&self, class: Option<&str>, path: &str) -> Found<ObjectPath> {
        let classes = self.classes;
        if class.is_some_and(|class| class.eq_ignore_ascii_case("Class")) {
            // A class, by name or path.
            return match classes.find_class_path(self.class, path) {
                Some(found) => Found::Is(ObjectPath::new("Class", found)),
                None if path.contains('.') => Found::Is(ObjectPath::new("Class", path)),
                None => Found::Unknown,
            };
        }
        let class = class.unwrap_or("Object");
        match path.split_once('.') {
            // A subobject of a class's `defaultproperties`, which is in the
            // class: `Class.Name` is in the class's package.
            Some((first, rest)) => match classes.project.class_from(self.class, first) {
                Some(owner) => match classes.class_path(owner) {
                    Some(owner) => Found::Is(ObjectPath::new(class, format!("{}.{}", owner, rest))),
                    None => Found::Unknown,
                },
                // A subobject's name after a package: which subobject of
                // that name the engine finds isn't known.
                None if !rest.contains('.') && classes.has_subobject(self.class, rest) => {
                    Found::Unknown
                }
                // An object by its path, as it's written.
                None => Found::Is(ObjectPath::new(class, path)),
            },
            // A subobject of the class's `defaultproperties`, or of a
            // parent's, found by its name.
            None => {
                for owner in classes.project.chain(self.class) {
                    let parsed = classes.default_properties(owner);
                    let subobject = parsed.subobjects.iter().find(|s| {
                        s.name
                            .as_deref()
                            .is_some_and(|name| name.eq_ignore_ascii_case(path))
                    });
                    if let Some(subobject) = subobject {
                        return match classes.class_path(owner) {
                            Some(outer) => Found::Is(ObjectPath::new(
                                subobject.class.as_deref().unwrap_or(class),
                                format!("{}.{}", outer, path),
                            )),
                            None => Found::Unknown,
                        };
                    }
                }
                Found::Unknown
            }
        }
    }

    fn delegate(&self, object: &str, function: &str) -> Found<(ObjectPath, String)> {
        let classes = self.classes;
        let project = classes.project;
        if !object.eq_ignore_ascii_case(project.name(self.class)) {
            return Found::Unknown;
        }
        let Some(path) = classes.class_path(self.class) else {
            return Found::Unknown;
        };
        let declared = match project.lookup(self.class, Namespace::Function, function) {
            Lookup::Found(found) => Some(project.symbol(found).name.to_string()),
            Lookup::NotFound => None,
            Lookup::Unknown => match classes.library_base(self.class) {
                Some(base) => classes.library.find_function(&base, function),
                None => return Found::Unknown,
            },
        };
        match declared {
            Some(function) => Found::Is((ObjectPath::new("Class", path), function)),
            None => Found::Missing,
        }
    }
}
