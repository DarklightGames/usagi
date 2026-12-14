//! What a class is, beyond its properties ([`ClassInfo`]), and which classes
//! extend which ([`ClassIndex`]), from compiled packages.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use usagi_pkg::{ObjectRef, Packages, Scope};

use crate::CompiledClasses;

/// `CLASS_Abstract`: the class can't be placed or spawned (`abstract`).
pub const CLASS_ABSTRACT: u32 = 0x0000_0001;
/// `CLASS_Config`: the class loads its `config` properties from an `.ini`
/// file.
pub const CLASS_CONFIG: u32 = 0x0000_0004;
/// `CLASS_Transient`: the class's objects are never saved (`transient`).
pub const CLASS_TRANSIENT: u32 = 0x0000_0008;
/// `CLASS_Localized`: the class has localized properties.
pub const CLASS_LOCALIZED: u32 = 0x0000_0020;
/// `CLASS_Placeable`: the editor can place the class's actors in a map
/// (`placeable`).
pub const CLASS_PLACEABLE: u32 = 0x0000_0200;
/// `CLASS_PerObjectConfig`: each object loads its config from a section of
/// its own (`perobjectconfig`).
pub const CLASS_PER_OBJECT_CONFIG: u32 = 0x0000_0400;
/// `CLASS_EditInlineNew`: the editor can create the class's objects inside a
/// property (`editinlinenew`).
pub const CLASS_EDIT_INLINE_NEW: u32 = 0x0000_1000;
/// `CLASS_CollapseCategories`: the editor shows the class's properties
/// without their categories (`collapsecategories`).
pub const CLASS_COLLAPSE_CATEGORIES: u32 = 0x0000_2000;

/// `RF_Native`: the object (here, a class) is declared in C++.
const RF_NATIVE: u32 = 0x0400_0000;

/// A class, as `UClass::Serialize` reads it, apart from its properties
/// (see [`Layout`](crate::Layout)) and defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassInfo {
    /// `Package.Class`.
    pub path: String,
    /// The superclass's path; `None` for a class with none (`Object`).
    pub superclass: Option<String>,
    /// `CLASS_` flags.
    pub flags: u32,
    /// Whether it's declared in C++ (`native`).
    pub native: bool,
    /// The class its objects must be inside (`within`), from version 62.
    pub within: Option<String>,
    /// Its config file's name (`config(User)`; `System`, the game's main
    /// `.ini`, if it names none), from version 62.
    pub config_name: Option<String>,
    /// The editor categories it hides (`hidecategories`), from version 99.
    pub hidden_categories: Vec<String>,
}

impl ClassInfo {
    pub fn is_abstract(&self) -> bool {
        self.flags & CLASS_ABSTRACT != 0
    }

    pub fn is_placeable(&self) -> bool {
        self.flags & CLASS_PLACEABLE != 0
    }

    pub fn is_config(&self) -> bool {
        self.flags & CLASS_CONFIG != 0
    }

    pub fn is_per_object_config(&self) -> bool {
        self.flags & CLASS_PER_OBJECT_CONFIG != 0
    }
}

impl CompiledClasses {
    /// What a class is, read from its package.
    ///
    /// # Errors
    ///
    /// Why the class can't be read: it isn't a class, or its data is cut
    /// short or wrong.
    pub fn class_info(&self, class: &Scope) -> usagi_pkg::Result<ClassInfo> {
        let package = &class.package;
        let (data, _) = package.class(class.export)?;
        let path = |object: ObjectRef| package.full_path(object);
        let name = |name: usagi_pkg::archive::NameRef| package.name(name.0 as usize).to_string();
        Ok(ClassInfo {
            path: path(ObjectRef::Export(class.export)).expect("an export"),
            superclass: path(data.state.structure.field.super_field),
            flags: data.flags,
            native: package.exports()[class.export].flags.0 & RF_NATIVE != 0,
            within: data.within.and_then(path),
            config_name: data.config_name.map(name),
            hidden_categories: data
                .hide_categories
                .unwrap_or_default()
                .into_iter()
                .map(name)
                .collect(),
        })
    }

    /// The functions called `name` (in any case; an operator is called by
    /// its symbol, `==`) that `class` and its superclasses declare,
    /// nearest first: what a call is checked against, with each one's
    /// parameters, return value, flags, native number and operator
    /// precedence. Overloaded operators are several. `None` if a class on
    /// the way can't be read.
    pub fn find_functions(
        &self,
        class: &Scope,
        name: &str,
    ) -> Option<Vec<std::sync::Arc<usagi_pkg::FunctionDecl>>> {
        self.packages().find_functions(class, name)
    }

    /// The same for the functions of the state `state`, in `class` or its
    /// superclasses.
    pub fn find_state_functions(
        &self,
        class: &Scope,
        state: &str,
        name: &str,
    ) -> Option<Vec<std::sync::Arc<usagi_pkg::FunctionDecl>>> {
        self.packages().find_state_functions(class, state, name)
    }

    /// The class at `path` (`Engine.Actor`, in any case), found in its
    /// package by the packages' search paths. `None` if there's no such
    /// package or class.
    pub fn find_class(&self, path: &str) -> Option<Scope> {
        self.packages().class_scope(path)
    }
}

/// A class in a [`ClassIndex`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedClass {
    /// `Package.Class`.
    pub path: String,
    /// The superclass's path; `None` for a class with none, or one whose
    /// data couldn't be read (see [`ClassIndex::errors`]).
    pub superclass: Option<String>,
}

/// Every class in some packages, and which extends which: what an editor's
/// class browser shows. Only each class's name and superclass are read.
#[derive(Debug, Clone, Default)]
pub struct ClassIndex {
    classes: Vec<IndexedClass>,
    /// Classes by lowercase path.
    by_path: HashMap<String, usize>,
    /// Each class's subclasses, in order of path.
    children: Vec<Vec<usize>>,
    errors: Vec<String>,
}

impl ClassIndex {
    /// The classes in the packages named `names`, found by `packages`'s
    /// search paths. A package that can't be read, or a class whose
    /// superclass can't be, is in [`errors`](ClassIndex::errors), and the
    /// rest are still indexed.
    pub fn build<'a>(packages: &Packages, names: impl IntoIterator<Item = &'a str>) -> ClassIndex {
        let mut index = ClassIndex::default();
        for name in names {
            let Some(package) = packages.get(name) else {
                index
                    .errors
                    .push(format!("{} can't be found or read", name));
                continue;
            };
            for (e, export) in package.exports().iter().enumerate() {
                if export.class != ObjectRef::Null {
                    continue;
                }
                let path = package.full_path(ObjectRef::Export(e)).expect("an export");
                if index.by_path.contains_key(&path.to_lowercase()) {
                    continue;
                }
                let superclass = match package.class(e) {
                    Ok((class, _)) => package.full_path(class.state.structure.field.super_field),
                    Err(error) => {
                        index.errors.push(format!(
                            "{} can't be read: {}",
                            package.reference(ObjectRef::Export(e)),
                            error
                        ));
                        None
                    }
                };
                index
                    .by_path
                    .insert(path.to_lowercase(), index.classes.len());
                index.classes.push(IndexedClass { path, superclass });
            }
        }
        index.children = vec![Vec::new(); index.classes.len()];
        for (i, class) in index.classes.iter().enumerate() {
            if let Some(parent) = class.superclass.as_deref().and_then(|p| index.find(p)) {
                index.children[parent].push(i);
            }
        }
        let classes = &index.classes;
        for children in &mut index.children {
            children.sort_by_key(|&i| classes[i].path.to_lowercase());
        }
        index
    }

    /// The classes in every script package (`.u`) on `packages`'s search
    /// paths.
    pub fn of_scripts(packages: &Packages) -> ClassIndex {
        let names: Vec<String> = packages
            .available()
            .iter()
            .filter(|path| is_script(path))
            .map(|path| usagi_pkg::package_name(path))
            .collect();
        ClassIndex::build(packages, names.iter().map(String::as_str))
    }

    /// Every class, in the order they were found.
    pub fn classes(&self) -> &[IndexedClass] {
        &self.classes
    }

    /// The class at `path` (`Engine.Actor`, in any case).
    pub fn find(&self, path: &str) -> Option<usize> {
        self.by_path.get(&path.to_lowercase()).copied()
    }

    /// The class's subclasses, in order of path.
    pub fn subclasses(&self, class: usize) -> &[usize] {
        &self.children[class]
    }

    /// The classes whose superclass isn't in the index: the tops of its
    /// trees (`Core.Object`, if `Core` is indexed), in order of path.
    pub fn roots(&self) -> Vec<usize> {
        let mut roots: Vec<usize> = (0..self.classes.len())
            .filter(|&i| {
                self.classes[i]
                    .superclass
                    .as_deref()
                    .and_then(|parent| self.find(parent))
                    .is_none()
            })
            .collect();
        roots.sort_by_key(|&i| self.classes[i].path.to_lowercase());
        roots
    }

    /// Whether `class` is `ancestor` or extends it.
    pub fn is_a(&self, class: usize, ancestor: usize) -> bool {
        let mut current = Some(class);
        for _ in 0..=self.classes.len() {
            match current {
                Some(c) if c == ancestor => return true,
                Some(c) => {
                    current = self.classes[c]
                        .superclass
                        .as_deref()
                        .and_then(|parent| self.find(parent));
                }
                None => return false,
            }
        }
        // The superclasses loop.
        false
    }

    /// What couldn't be read.
    pub fn errors(&self) -> &[String] {
        &self.errors
    }
}

/// Whether a file is a script package: its extension is `.u`, in any case.
/// The names of every class in the script packages (`.u`) on `packages`'s
/// search paths, and of those the engine declares in C++ alone
/// ([`usagi_pkg::NATIVE_CLASSES`]), in lowercase. Only the packages' tables
/// are read.
pub fn class_names(packages: &Packages) -> HashSet<String> {
    let mut names: HashSet<String> = (usagi_pkg::NATIVE_CLASSES.iter())
        .map(|native| native.name().to_lowercase())
        .collect();
    let scripts = (packages.available().into_iter()).filter(|path| is_script(path));
    // A package that can't be read has no classes to add.
    for package in scripts.flat_map(|path| packages.get(&usagi_pkg::package_name(&path))) {
        for (e, export) in package.exports().iter().enumerate() {
            if export.class == ObjectRef::Null {
                let name = package.object_name(ObjectRef::Export(e));
                names.extend(name.map(str::to_lowercase));
            }
        }
    }
    names
}

fn is_script(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("u"))
}
