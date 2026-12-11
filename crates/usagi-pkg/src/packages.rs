//! A set of packages that refer to each other: finding a package by name,
//! resolving imports to the exports they name (`ULinkerLoad::VerifyImport`
//! in `Core/Src/UnLinker.cpp`), and finding the declarations of a class's
//! or struct's properties, through its superclasses, which may be in other
//! packages.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use crate::class::PropertyKind;
use crate::disasm::NativeFunction;
use crate::native::{NativeStruct, native_class};
use crate::{ObjectRef, Package, Result};

/// `RF_Public`: other packages can import the object.
const RF_PUBLIC: u32 = 0x0000_0004;

/// `CPF_Edit`: the property can be changed in the editor.
pub(crate) const CPF_EDIT: u32 = 0x0000_0001;

/// `CPF_EditConstArray`: the editor can't add or remove a dynamic array's
/// elements.
pub(crate) const CPF_EDIT_CONST_ARRAY: u32 = 0x0000_0040;

/// `CPF_Native`: the property isn't stored; C++ serializes it.
pub(crate) const CPF_NATIVE: u32 = 0x0000_1000;

/// `CPF_Transient`: the property isn't stored in packages.
pub(crate) const CPF_TRANSIENT: u32 = 0x0000_2000;

/// `CPF_Parm`: the property is a function's parameter (or its return
/// value).
pub const CPF_PARM: u32 = 0x0000_0080;

/// `CPF_ReturnParm`: the property is a function's return value.
pub const CPF_RETURN_PARM: u32 = 0x0000_0400;

/// How many superclasses or outers are followed before giving up, in case
/// a package refers to itself in a loop.
pub(crate) const MAX_CHAIN: usize = 64;

/// Where to look for packages: files named `<Package><extension>` in a
/// folder. A game's `Paths` setting (`../Textures/*.utx`) is a list of them
/// (`appFindPackageFile`, `Core/Src/UnMisc.cpp`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SearchPath {
    pub dir: PathBuf,
    /// Including the dot: `.utx`.
    pub extension: String,
}

impl SearchPath {
    /// A `Paths` entry, relative to `base` (the game's `System` folder): the
    /// folder is what comes before the `*`, the extension what comes after.
    pub fn from_pattern(base: &Path, pattern: &str) -> SearchPath {
        let pattern = pattern.replace('\\', "/");
        let (dir, extension) = pattern.split_once('*').unwrap_or((&pattern, ""));
        SearchPath {
            dir: base.join(dir),
            extension: extension.to_string(),
        }
    }
}

/// A struct, class, state or function: an export of a package.
#[derive(Clone)]
pub struct Scope {
    pub package: Arc<Package>,
    pub export: usize,
}

impl std::fmt::Debug for Scope {
    /// The object's reference, not the whole package.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}",
            self.package.reference(ObjectRef::Export(self.export))
        )
    }
}

impl PartialEq for Scope {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.package, &other.package) && self.export == other.export
    }
}

impl Eq for Scope {}

impl std::hash::Hash for Scope {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::ptr::hash(Arc::as_ptr(&self.package), state);
        self.export.hash(state);
    }
}

/// A class or struct whose properties are declared: one a package exports,
/// or one the engine declares in C++ alone.
#[derive(Debug, Clone, PartialEq)]
pub enum StructRef {
    Script(Scope),
    Native(Arc<NativeStruct>),
}

/// A property's type, with what it refers to resolved.
#[derive(Debug, Clone, PartialEq)]
pub enum Type {
    /// A byte, and its enum if it's one.
    Byte(Option<Scope>),
    Int,
    Bool,
    Float,
    /// An object or a class, with the class of the objects it holds and,
    /// for a class, the class they extend, by path (`Engine.Material`), as
    /// the package's tables name them.
    Object {
        class: Option<String>,
        meta_class: Option<String>,
    },
    Name,
    Str,
    Delegate,
    Pointer,
    Map,
    Array(Box<Type>),
    FixedArray(Box<Type>, i32),
    /// A struct, by name, and its declaration if it was found.
    Struct(String, Option<StructRef>),
    /// A type whose declaration couldn't be read.
    Unknown,
}

impl Type {
    /// The type's ID in a property tag (`UProperty::GetID`, the index of its
    /// class's name): a class property's is an object property's.
    pub fn id(&self) -> u8 {
        match self {
            Type::Byte(_) => 1,
            Type::Int => 2,
            Type::Bool => 3,
            Type::Float => 4,
            Type::Object { .. } => 5,
            Type::Name => 6,
            Type::Delegate => 7,
            Type::Array(_) => 9,
            Type::Struct(..) => 10,
            Type::Str => 13,
            Type::Map => 14,
            Type::FixedArray(..) => 15,
            Type::Pointer => 16,
            Type::Unknown => 0,
        }
    }
}

/// A property's declaration, with its type resolved.
#[derive(Debug, Clone, PartialEq)]
pub struct Decl {
    pub name: String,
    pub array_dim: i32,
    /// `CPF_` flags.
    pub flags: u32,
    /// Its editor category (`var(Category)`); `None` if it has none.
    pub category: String,
    /// Its comment (`CPF_CommentString`), if it has one.
    pub comment: Option<String>,
    pub ty: Type,
}

impl Decl {
    /// Whether the engine reads the property from a package
    /// (`UProperty::ShouldSerializeValue`): it isn't native or transient.
    pub fn is_stored(&self) -> bool {
        self.flags & (CPF_NATIVE | CPF_TRANSIENT) == 0
    }
}

/// A function's declaration: what a call to it is checked against, and what
/// it compiles to. Read from its `Function` export and its children.
#[derive(Debug, Clone, PartialEq)]
pub struct FunctionDecl {
    /// The export's name. For an operator it's its signature, which tells
    /// overloads apart (`EqualEqual_IntInt`, `Subtract_PreFloat`); for any
    /// other function it's the name it's called by.
    pub name: String,
    /// The name it's called by (`UStruct::FriendlyName`): the symbol of an
    /// operator (`==`), otherwise [`name`](FunctionDecl::name).
    pub friendly_name: String,
    /// `FUNC_` flags (`Core/Inc/UnStack.h`).
    pub flags: u32,
    /// The function's native number (`native(242)`); 0 if it has none.
    pub native: u16,
    /// The precedence of an operator (`operator(24)`); 0 for any other
    /// function.
    pub operator_precedence: u8,
    /// Its parameters in the order they're passed, then its return value
    /// (`CPF_ReturnParm`, named `ReturnValue`) if it has one. Its locals
    /// aren't here: they're [`locals`](FunctionDecl::locals).
    pub parameters: Vec<Arc<Decl>>,
    /// Its local variables, in the order they're linked after its
    /// parameters.
    pub locals: Vec<Arc<Decl>>,
    /// The function's export.
    pub scope: Scope,
}

impl FunctionDecl {
    /// Its return value, if it has one.
    pub fn return_value(&self) -> Option<&Arc<Decl>> {
        self.parameters
            .iter()
            .find(|decl| decl.flags & CPF_RETURN_PARM != 0)
    }

    /// The parameters that are passed, without the return value.
    pub fn arguments(&self) -> impl Iterator<Item = &Arc<Decl>> {
        self.parameters
            .iter()
            .filter(|decl| decl.flags & CPF_RETURN_PARM == 0)
    }
}

/// What looking for a property's declaration found.
#[derive(Debug, Clone, PartialEq)]
pub enum Lookup {
    Found(Arc<Decl>),
    /// The struct and its superclasses were all read, and none declares it.
    Missing,
    /// It isn't in what could be read, but a superclass couldn't be read.
    Unknown,
}

/// A struct's own properties, and its superclass.
#[derive(Debug)]
struct StructInfo {
    properties: Vec<Arc<Decl>>,
    /// `Some(None)` if it has no superclass; `None` if it has one that
    /// couldn't be found.
    super_scope: Option<Option<Scope>>,
}

/// A class's or state's own functions, and its states.
#[derive(Debug)]
struct FunctionsInfo {
    functions: Vec<Arc<FunctionDecl>>,
    /// The states it declares, with their export's index.
    states: Vec<(String, usize)>,
}

/// A package's classes by lowercase name, and how many exports were looked
/// at to find them.
#[derive(Debug, Clone)]
struct ClassIndex {
    exports: usize,
    classes: Arc<HashMap<String, usize>>,
    /// Each class's export and name, as the package names it.
    names: Arc<Vec<(usize, Arc<str>)>>,
}

impl ClassIndex {
    fn of(package: &Package) -> ClassIndex {
        ClassIndex {
            exports: 0,
            classes: Arc::default(),
            names: Arc::default(),
        }
        .extended(package)
    }

    /// With the classes among `package`'s exports after those already
    /// looked at.
    fn extended(mut self, package: &Package) -> ClassIndex {
        let exports = package.exports();
        let mut added: Option<HashMap<String, usize>> = None;
        for (i, export) in exports.iter().enumerate().skip(self.exports) {
            if export.class == ObjectRef::Null && export.outer == ObjectRef::Null {
                let name = package.name(export.object_name).to_lowercase();
                if !self.classes.contains_key(&name) {
                    added
                        .get_or_insert_with(|| (*self.classes).clone())
                        .entry(name)
                        .or_insert_with(|| {
                            Arc::make_mut(&mut self.names)
                                .push((i, Arc::clone(&package.names()[export.object_name].name)));
                            i
                        });
                }
            }
        }
        if let Some(added) = added {
            self.classes = Arc::new(added);
        }
        self.exports = exports.len();
        self
    }

    /// The index of `package`, which replaces the package this is the
    /// index of: this one extended, if its classes are still where they
    /// were (the package was added to, as it's being made).
    fn replaced_by(self, package: &Package) -> ClassIndex {
        let exports = package.exports();
        let kept = self.exports <= exports.len()
            && self.names.iter().all(|(i, name)| {
                let export = &exports[*i];
                // A name kept from the package before is the same `Arc`.
                let now = &package.names()[export.object_name].name;
                export.class == ObjectRef::Null
                    && export.outer == ObjectRef::Null
                    && (Arc::ptr_eq(now, name) || now.eq_ignore_ascii_case(name))
            });
        if kept {
            self.extended(package)
        } else {
            ClassIndex::of(package)
        }
    }
}

/// What's worked out about packages' exports, by the package's lowercase
/// name and the export: forgotten a package at a time.
#[derive(Debug)]
struct PerPackage<V>(RwLock<HashMap<String, HashMap<usize, V>>>);

impl<V> Default for PerPackage<V> {
    fn default() -> Self {
        PerPackage(RwLock::default())
    }
}

impl<V: Clone> PerPackage<V> {
    fn get(&self, (package, export): &(String, usize)) -> Option<V> {
        let all = self.0.read().expect("lock");
        all.get(package)?.get(export).cloned()
    }

    fn insert(&self, (package, export): (String, usize), value: V) {
        let mut all = self.0.write().expect("lock");
        all.entry(package).or_default().insert(export, value);
    }

    fn remove(&self, package: &str) {
        self.0.write().expect("lock").remove(package);
    }
}

/// Packages that refer to each other, loaded as they're needed from
/// directories, and declarations read from them, cached.
#[derive(Debug, Default)]
pub struct Packages {
    paths: Vec<SearchPath>,
    /// The files in each folder of `paths`, by lowercase name.
    dirs: Mutex<HashMap<PathBuf, HashMap<String, PathBuf>>>,
    /// Packages by lowercase name; `None` if it couldn't be read.
    loaded: RwLock<HashMap<String, Option<Arc<Package>>>>,
    /// The packages read or added, by lowercase name, in the order they
    /// were first.
    order: RwLock<Vec<String>>,
    structs: PerPackage<Arc<StructInfo>>,
    functions: PerPackage<Arc<FunctionsInfo>>,
    resolved: PerPackage<Option<Scope>>,
    /// Each package's classes (exports of no class and no outer), by
    /// lowercase name: the first of a name.
    classes: RwLock<HashMap<String, ClassIndex>>,
    /// Each package's [`ExportIndex`], with the package it's of.
    indexes: RwLock<HashMap<String, IndexOf>>,
    /// The native functions each package's classes declare.
    natives: RwLock<HashMap<String, Arc<Vec<(u16, NativeFunction)>>>>,
    /// Whether [`get`](Packages::get) notes the packages it's asked for,
    /// and those it has: by lowercase name, each once, first asked first.
    recording: std::sync::atomic::AtomicBool,
    requests: Mutex<(Vec<Request>, std::collections::HashSet<String>)>,
}

/// What [`Packages`] was asked to do, as noted since
/// [`record_requests`](Packages::record_requests).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// The first [`get`](Packages::get) of a package, by lowercase name,
    /// whether it was found or not.
    Get(String),
    /// An [`add`](Packages::add) of a package, by lowercase name, that
    /// loaded it: none of that name had been.
    Add(String),
}

/// A package, and its exports' index.
type IndexOf = (Arc<Package>, Arc<ExportIndex>);

/// A package's exports by path and by name, to find objects without going
/// through every export (see [`Packages::export_index`]).
#[derive(Debug, Default)]
pub struct ExportIndex {
    /// Each export by its lowercase [full path](Package::full_path); of
    /// exports at one path, the last.
    pub by_path: HashMap<String, usize>,
    /// The exports whose lowercase full path ends in each name (after its
    /// last `.`), in order.
    pub by_name: HashMap<String, Vec<usize>>,
}

impl ExportIndex {
    fn of(package: &Package) -> ExportIndex {
        let mut index = ExportIndex::default();
        for i in 0..package.exports().len() {
            let path = package
                .full_path(ObjectRef::Export(i))
                .expect("an export has a name, so a path")
                .to_lowercase();
            let name = path.rsplit('.').next().unwrap_or_default();
            index.by_name.entry(name.to_string()).or_default().push(i);
            index.by_path.insert(path, i);
        }
        index
    }
}

impl Packages {
    /// A set that looks for packages in `paths`, in order: the first file
    /// that's there, by name in any case, is the package.
    pub fn new(paths: Vec<SearchPath>) -> Packages {
        Packages {
            paths,
            ..Packages::default()
        }
    }

    /// Adds a package that has been read, in place of any of the same name.
    /// What was worked out about the one it replaces is forgotten.
    pub fn add(&self, package: Package) -> Arc<Package> {
        let package = Arc::new(package);
        let name = package.name.to_lowercase();
        self.structs.remove(&name);
        self.functions.remove(&name);
        self.resolved.remove(&name);
        self.indexes.write().expect("lock").remove(&name);
        self.natives.write().expect("lock").remove(&name);
        {
            let mut classes = self.classes.write().expect("lock");
            if let Some(index) = classes.remove(&name) {
                classes.insert(name.clone(), index.replaced_by(&package));
            }
        }
        let replaced = self
            .loaded
            .write()
            .expect("lock")
            .insert(name.clone(), Some(Arc::clone(&package)));
        if !matches!(replaced, Some(Some(_))) {
            if self.recording.load(std::sync::atomic::Ordering::Relaxed) {
                let mut requests = self.requests.lock().expect("lock");
                requests.1.insert(name.clone());
                requests.0.push(Request::Add(name.clone()));
            }
            self.order.write().expect("lock").push(name);
        }
        package
    }

    /// The exports of package `name` by path and by name, worked out the
    /// first time they're asked for and kept until the package is replaced
    /// ([`add`](Packages::add)). `None` if there's no such package.
    pub fn export_index(&self, name: &str) -> Option<Arc<ExportIndex>> {
        let package = self.get(name)?;
        let key = name.to_lowercase();
        if let Some((of, index)) = self.indexes.read().expect("lock").get(&key)
            && Arc::ptr_eq(of, &package)
        {
            return Some(Arc::clone(index));
        }
        let index = Arc::new(ExportIndex::of(&package));
        self.indexes
            .write()
            .expect("lock")
            .insert(key, (package, Arc::clone(&index)));
        Some(index)
    }

    /// The functions with a native number that the code in `package` can
    /// call, by their number: those its classes and the classes of the
    /// packages it imports, and theirs in turn, declare. A call stores only
    /// the number, which the engine looks up in the natives of every
    /// package loaded, so the function's package isn't among the call's
    /// imports; but the code could only be compiled with it loaded.
    /// Functions in states aren't looked at. A package that can't be found
    /// is left out. `package` should be one of these packages (see
    /// [`add`](Packages::add)).
    pub fn natives(&self, package: &Arc<Package>) -> HashMap<u16, Vec<NativeFunction>> {
        let mut table: HashMap<u16, Vec<NativeFunction>> = HashMap::new();
        let mut seen = std::collections::HashSet::from([package.name.to_lowercase()]);
        let mut queue = vec![Arc::clone(package)];
        while let Some(next) = queue.pop() {
            for (index, function) in self.own_natives(&next).iter() {
                let functions = table.entry(*index).or_default();
                if !functions.contains(function) {
                    functions.push(function.clone());
                }
            }
            for import in next.imports() {
                let name = next.name(import.object_name);
                if import.outer == ObjectRef::Null
                    && seen.insert(name.to_lowercase())
                    && let Some(imported) = self.get(name)
                {
                    queue.push(imported);
                }
            }
        }
        for functions in table.values_mut() {
            functions.sort_by(|a, b| a.path.cmp(&b.path));
        }
        table
    }

    /// The functions with a native number that `package`'s classes
    /// declare, worked out the first time they're asked for and kept until
    /// the package is replaced.
    fn own_natives(&self, package: &Arc<Package>) -> Arc<Vec<(u16, NativeFunction)>> {
        let key = package.name.to_lowercase();
        if let Some(natives) = self.natives.read().expect("lock").get(&key) {
            return Arc::clone(natives);
        }
        let mut natives = Vec::new();
        for (export, entry) in package.exports().iter().enumerate() {
            if entry.class != ObjectRef::Null || entry.outer != ObjectRef::Null {
                continue;
            }
            let scope = Scope {
                package: Arc::clone(package),
                export,
            };
            for function in self.own_functions(&scope).unwrap_or_default() {
                if function.native != 0 {
                    let path = function
                        .scope
                        .package
                        .full_path(ObjectRef::Export(function.scope.export))
                        .expect("an export");
                    let symbol = (function.friendly_name != function.name)
                        .then(|| function.friendly_name.clone());
                    natives.push((function.native, NativeFunction { path, symbol }));
                }
            }
        }
        let natives = Arc::new(natives);
        self.natives
            .write()
            .expect("lock")
            .insert(key, Arc::clone(&natives));
        natives
    }

    /// The names (lower case) of the packages read or added so far, in the
    /// order they were first: the order the engine would have loaded them
    /// in, as far as these packages know.
    pub fn load_order(&self) -> Vec<String> {
        self.order.read().expect("lock").clone()
    }

    /// The package named `name` (in any case): one added, or the file in
    /// the directories, opened with [`Package::open`] (its data is read when
    /// it's first needed, and the file mustn't change before then). `None`
    /// if there's none, or it can't be read.
    pub fn get(&self, name: &str) -> Option<Arc<Package>> {
        let key = name.to_lowercase();
        if self.recording.load(std::sync::atomic::Ordering::Relaxed) {
            let mut requests = self.requests.lock().expect("lock");
            if requests.1.insert(key.clone()) {
                requests.0.push(Request::Get(key.clone()));
            }
        }
        if let Some(package) = self.loaded.read().expect("lock").get(&key) {
            return package.clone();
        }
        let path = self.paths.iter().find_map(|search| {
            let file = format!("{}{}", key, search.extension.to_lowercase());
            self.find_file(&search.dir, &file)
        });
        // Only the tables are read until an export's data is needed: most
        // packages are only looked into.
        let package = path
            .and_then(|path| Package::open(&path).ok())
            .map(Arc::new);
        // Another thread may have read it meanwhile: keep the first, so that
        // a package is one `Arc` (scopes compare packages by identity).
        self.loaded
            .write()
            .expect("lock")
            .entry(key.clone())
            .or_insert_with(|| {
                if package.is_some() {
                    self.order.write().expect("lock").push(key);
                }
                package
            })
            .clone()
    }

    /// Starts noting what the packages are asked for (see
    /// [`requests`](Packages::requests)), forgetting any noted before.
    pub fn record_requests(&self) {
        *self.requests.lock().expect("lock") = Default::default();
        self.recording
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Stops noting the packages asked for.
    pub fn stop_recording(&self) {
        self.recording
            .store(false, std::sync::atomic::Ordering::Relaxed);
    }

    /// What's been asked of the packages since
    /// [`record_requests`](Packages::record_requests), in order: each
    /// package the first time it's asked for, and each added that wasn't
    /// loaded. Doing the same again, in the same state, loads the same
    /// packages in the same order.
    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().expect("lock").0.clone()
    }

    /// How many packages [`requests`](Packages::requests) has.
    pub fn request_count(&self) -> usize {
        self.requests.lock().expect("lock").0.len()
    }

    /// The file [`get`](Packages::get) would read package `name` from,
    /// without reading it: `None` if there's none. A package that's been
    /// [added](Packages::add) or read already is still looked for in the
    /// directories.
    pub fn locate(&self, name: &str) -> Option<PathBuf> {
        let key = name.to_lowercase();
        self.paths.iter().find_map(|search| {
            let file = format!("{}{}", key, search.extension.to_lowercase());
            self.find_file(&search.dir, &file)
        })
    }

    /// Whether package `name` has been added or read, or looked for and
    /// not found.
    pub fn is_loaded(&self, name: &str) -> Option<bool> {
        self.loaded
            .read()
            .expect("lock")
            .get(&name.to_lowercase())
            .map(Option::is_some)
    }

    /// Every package file in the directories that [`get`](Packages::get)
    /// would find: for each name, the first, in the order of the search
    /// paths. Each search path's files are in order of name.
    pub fn available(&self) -> Vec<PathBuf> {
        let mut seen = std::collections::HashSet::new();
        let mut found = Vec::new();
        for search in &self.paths {
            let extension = search.extension.to_lowercase();
            let mut files: Vec<(String, PathBuf)> = self.with_files(&search.dir, |files| {
                files
                    .iter()
                    .filter_map(|(name, path)| {
                        let package = name.strip_suffix(&extension)?;
                        Some((package.to_string(), path.clone()))
                    })
                    .collect()
            });
            files.sort();
            for (package, path) in files {
                if seen.insert(package) {
                    found.push(path);
                }
            }
        }
        found
    }

    /// The file in `dir` named `name` (lowercase), in any case.
    fn find_file(&self, dir: &Path, name: &str) -> Option<PathBuf> {
        self.with_files(dir, |files| files.get(name).cloned())
    }

    /// Calls `f` with the files in `dir`, by lowercase name. Each folder is
    /// listed once.
    fn with_files<T>(&self, dir: &Path, f: impl FnOnce(&HashMap<String, PathBuf>) -> T) -> T {
        let mut dirs = self.dirs.lock().expect("lock");
        let files = dirs.entry(dir.to_path_buf()).or_insert_with(|| {
            std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| {
                    let name = entry.file_name().to_string_lossy().to_lowercase();
                    (name, entry.path())
                })
                .collect()
        });
        f(files)
    }

    /// The export an object reference in `package` is: itself if it's an
    /// export, or the export an import resolves to. `None` for `None`, for
    /// a package, or for an import that doesn't resolve.
    pub fn resolve(&self, package: &Arc<Package>, object: ObjectRef) -> Option<Scope> {
        match object {
            ObjectRef::Null => None,
            ObjectRef::Export(export) => Some(Scope {
                package: Arc::clone(package),
                export,
            }),
            ObjectRef::Import(import) => {
                let key = (package.name.to_lowercase(), import);
                if let Some(scope) = self.resolved.get(&key) {
                    return scope;
                }
                let scope = self.resolve_import(package, import);
                self.resolved.insert(key, scope.clone());
                scope
            }
        }
    }

    /// `ULinkerLoad::VerifyImport`, for an import that isn't a package. An
    /// import's outers can't loop: [`Package::read`] checks.
    fn resolve_import(&self, package: &Arc<Package>, import: usize) -> Option<Scope> {
        let imp = &package.imports()[import];
        let ObjectRef::Import(outer) = imp.outer else {
            // A package: not an export.
            return None;
        };
        // The package it's in, and the export its outer resolved to.
        let (target, outer_export) = if package.imports()[outer].outer == ObjectRef::Null {
            let name = package.name(package.imports()[outer].object_name);
            (self.get(name)?, None)
        } else {
            let outer = self.resolve_import(package, outer)?;
            (outer.package, Some(outer.export))
        };
        let name = package.name(imp.object_name);
        let class_name = package.name(imp.class_name);
        let class_package = package.name(imp.class_package);
        let export = (0..target.exports().len()).find(|&i| {
            let export = &target.exports()[i];
            let outer_matches = match (export.outer, outer_export) {
                (ObjectRef::Null, _) => true,
                (ObjectRef::Export(o), Some(wanted)) => o == wanted,
                _ => false,
            };
            outer_matches
                && export.flags.0 & RF_PUBLIC != 0
                && target.name(export.object_name).eq_ignore_ascii_case(name)
                && target.class_name(export).eq_ignore_ascii_case(class_name)
                && class_package_name(&target, i).eq_ignore_ascii_case(class_package)
        })?;
        Some(Scope {
            package: target,
            export,
        })
    }

    /// The scope whose properties an export's tagged properties are: a
    /// class's own (its defaults), or otherwise its class's. `None` if the
    /// class can't be found.
    pub fn scope_of(&self, package: &Arc<Package>, export: usize) -> Option<Scope> {
        match package.exports()[export].class {
            ObjectRef::Null => Some(Scope {
                package: Arc::clone(package),
                export,
            }),
            class => self.resolve(package, class),
        }
    }

    /// The class whose properties an export's tagged properties are, as
    /// [`scope_of`](Packages::scope_of) finds it, or else one the engine
    /// declares in C++ alone. `None` if the class can't be found.
    pub fn class_of(&self, package: &Arc<Package>, export: usize) -> Option<StructRef> {
        if let Some(scope) = self.scope_of(package, export) {
            return Some(StructRef::Script(scope));
        }
        // An import, since `scope_of` finds an export or a class itself.
        let path = package
            .full_path(package.exports()[export].class)
            .expect("an import has a path");
        native_class(&path).map(StructRef::Native)
    }

    /// The class at `path` (`Engine.Actor`, in any case): the one its
    /// package exports, or else one the engine declares in C++ alone.
    pub fn find_class(&self, path: &str) -> Option<StructRef> {
        self.class_scope(path)
            .map(StructRef::Script)
            .or_else(|| native_class(path).map(StructRef::Native))
    }

    /// The objects a reference to `path` (`Package.Name`, or with groups,
    /// `Package.Group.Name`) of class `class` (`SoundGroup`) can stand for,
    /// as the engine looks it up among the objects it has loaded
    /// (`UObject::StaticFindObject` with `ANY_PACKAGE`, in
    /// `Core/Src/UnObj.cpp`, which UCC calls for object constants in code
    /// and in `defaultproperties`): every export of the package named as
    /// the path ends, anywhere inside what comes before it (at `path`
    /// itself, or in a group inside it, at any depth), whose class is
    /// `class` or extends it. Their full paths, in the package's order. The
    /// engine's object hash goes by name alone, and it takes whichever of
    /// them it loaded last, so when there are several, which one it finds
    /// depends on what was loaded before. `None` if the path names no
    /// package (it has no `.`), or the package can't be found.
    pub fn objects_named(&self, class: &str, path: &str) -> Option<Vec<String>> {
        let (outer, name) = path.rsplit_once('.')?;
        let package_name = outer.split('.').next().unwrap_or(outer);
        let (Some(package), Some(index)) =
            (self.get(package_name), self.export_index(package_name))
        else {
            return None;
        };
        let inside = format!("{}.", outer.to_lowercase());
        let mut found = Vec::new();
        for &i in index
            .by_name
            .get(&name.to_lowercase())
            .into_iter()
            .flatten()
        {
            let full = package
                .full_path(ObjectRef::Export(i))
                .expect("an export has a path");
            if full.to_lowercase().starts_with(&inside) && self.is_a(&package, i, class) {
                found.push(full);
            }
        }
        Some(found)
    }

    /// Whether an export's class is `class` (a name, in any case) or extends
    /// it. A class that can't be found extends nothing.
    fn is_a(&self, package: &Arc<Package>, export: usize, class: &str) -> bool {
        let mut path = match package.exports()[export].class {
            ObjectRef::Null => "Core.Class".to_string(),
            of => package.full_path(of).expect("a class has a path"),
        };
        loop {
            let last = path.rsplit('.').next().unwrap_or(&path);
            if last.eq_ignore_ascii_case(class) {
                return true;
            }
            let next = match self.class_scope(&path) {
                Some(scope) => match self.superclass(&scope) {
                    Some(Some(parent)) => parent
                        .package
                        .full_path(ObjectRef::Export(parent.export))
                        .expect("a class has a path"),
                    _ => return false,
                },
                None => match native_class(&path).and_then(|c| c.superclass) {
                    Some(parent) => parent.to_string(),
                    None => return false,
                },
            };
            path = next;
        }
    }

    /// The class at `path` (`Engine.Actor`, in any case) that its package
    /// exports, found by the search paths.
    pub fn class_scope(&self, path: &str) -> Option<Scope> {
        let (package_name, name) = path.split_once('.')?;
        let package = self.get(package_name)?;
        let key = package_name.to_lowercase();
        let found = self.classes.read().expect("lock").get(&key).cloned();
        let index = found.unwrap_or_else(|| {
            let index = ClassIndex::of(&package);
            self.classes
                .write()
                .expect("lock")
                .insert(key, index.clone());
            index
        });
        let export = *index.classes.get(&name.to_lowercase())?;
        Some(Scope { package, export })
    }

    /// The declaration of the property named `name` (in any case) in a
    /// class or struct or its superclasses, nearest first.
    pub fn find_in(&self, structure: &StructRef, name: &str) -> Lookup {
        let native = match structure {
            StructRef::Script(scope) => return self.find_property(scope, name),
            StructRef::Native(native) => native,
        };
        if let Some(decl) = native
            .properties
            .iter()
            .find(|d| d.name.eq_ignore_ascii_case(name))
        {
            return Lookup::Found(Arc::clone(decl));
        }
        // The table's classes don't loop.
        match native.superclass.map(|path| self.find_class(path)) {
            None => Lookup::Missing,
            Some(Some(parent)) => self.find_in(&parent, name),
            Some(None) => Lookup::Unknown,
        }
    }

    /// The properties of a struct, as
    /// [`struct_properties`](Packages::struct_properties) gives them. A
    /// struct declared in C++ extends none.
    pub fn struct_properties_in(&self, structure: &StructRef) -> Option<Vec<Arc<Decl>>> {
        match structure {
            StructRef::Script(scope) => self.struct_properties(scope),
            StructRef::Native(native) => Some(native.properties.clone()),
        }
    }

    /// The declaration of the property named `name` (in any case) in
    /// `scope` or its superclasses, nearest first.
    pub fn find_property(&self, scope: &Scope, name: &str) -> Lookup {
        let mut scope = scope.clone();
        for _ in 0..MAX_CHAIN {
            let Some(info) = self.struct_info(&scope) else {
                return Lookup::Unknown;
            };
            if let Some(decl) = info
                .properties
                .iter()
                .find(|d| d.name.eq_ignore_ascii_case(name))
            {
                return Lookup::Found(Arc::clone(decl));
            }
            match &info.super_scope {
                Some(Some(parent)) => scope = parent.clone(),
                Some(None) => return Lookup::Missing,
                None => return Lookup::Unknown,
            }
        }
        Lookup::Unknown
    }

    /// [`find_property`](Packages::find_property), and the class or struct
    /// that declares the property it finds. `None` if there isn't one, or
    /// it can't be told.
    pub fn find_declaration(&self, scope: &Scope, name: &str) -> Option<(Scope, Arc<Decl>)> {
        let mut scope = scope.clone();
        for _ in 0..MAX_CHAIN {
            let info = self.struct_info(&scope)?;
            if let Some(decl) = info
                .properties
                .iter()
                .find(|d| d.name.eq_ignore_ascii_case(name))
            {
                return Some((scope, Arc::clone(decl)));
            }
            match &info.super_scope {
                Some(Some(parent)) => scope = parent.clone(),
                _ => return None,
            }
        }
        None
    }

    /// The properties of `scope` and its superclasses, in the order
    /// `UStruct::SerializeBin` writes them: the struct's own, then its
    /// superclass's. `None` if one of them can't be read.
    pub fn struct_properties(&self, scope: &Scope) -> Option<Vec<Arc<Decl>>> {
        let mut properties = Vec::new();
        let mut scope = scope.clone();
        for _ in 0..MAX_CHAIN {
            let info = self.struct_info(&scope)?;
            properties.extend(info.properties.iter().cloned());
            match &info.super_scope {
                Some(Some(parent)) => scope = parent.clone(),
                Some(None) => return Some(properties),
                None => return None,
            }
        }
        None
    }

    /// The declarations of the properties a class or struct declares itself,
    /// in order, without its superclasses'. `None` if it can't be read.
    pub fn own_properties(&self, scope: &Scope) -> Option<Vec<Arc<Decl>>> {
        Some(self.struct_info(scope)?.properties.clone())
    }

    /// The functions a class declares itself, in the order its children
    /// are linked, without its superclasses' and without those in its
    /// states. `None` if it can't be read.
    pub fn own_functions(&self, scope: &Scope) -> Option<Vec<Arc<FunctionDecl>>> {
        Some(self.functions_info(scope)?.functions.clone())
    }

    /// The functions called `name` (in any case; an operator's symbol is its
    /// name) that `scope` and its
    /// superclasses declare, nearest first: more than one for an overloaded
    /// operator, and an overridden function is there once for each class
    /// that declares it. `None` if a class on the way can't be read.
    pub fn find_functions(&self, scope: &Scope, name: &str) -> Option<Vec<Arc<FunctionDecl>>> {
        let mut found = Vec::new();
        let mut scope = scope.clone();
        for _ in 0..MAX_CHAIN {
            let info = self.functions_info(&scope)?;
            found.extend(
                info.functions
                    .iter()
                    .filter(|function| function.friendly_name.eq_ignore_ascii_case(name))
                    .cloned(),
            );
            match self.superclass(&scope)? {
                Some(parent) => scope = parent,
                None => return Some(found),
            }
        }
        None
    }

    /// The state called `state` that `scope` or its nearest superclass
    /// declares. `None` if it has none, or a class on the way can't be read.
    pub fn find_state(&self, scope: &Scope, state: &str) -> Option<Scope> {
        let mut scope = scope.clone();
        for _ in 0..MAX_CHAIN {
            let info = self.functions_info(&scope)?;
            if let Some((_, export)) = info
                .states
                .iter()
                .find(|(declared, _)| declared.eq_ignore_ascii_case(state))
            {
                return Some(Scope {
                    package: Arc::clone(&scope.package),
                    export: *export,
                });
            }
            scope = self.superclass(&scope)??;
        }
        None
    }

    /// The function called `name` that the state `state` declares or
    /// inherits: its own, then those of the states it extends (the same
    /// state of a superclass, or the one named by `extends`), nearest
    /// first. `None` if there is none.
    pub fn find_in_state_chain(&self, state: &Scope, name: &str) -> Option<Arc<FunctionDecl>> {
        let mut state = state.clone();
        for _ in 0..MAX_CHAIN {
            let found = self
                .functions_info(&state)?
                .functions
                .iter()
                .find(|function| function.friendly_name.eq_ignore_ascii_case(name))
                .cloned();
            if found.is_some() {
                return found;
            }
            state = self.superclass(&state)??;
        }
        None
    }

    /// The functions that the state `state` of `scope` (or of its
    /// superclasses, nearest first) declares, named `name`. `None` if a
    /// class on the way can't be read.
    pub fn find_state_functions(
        &self,
        scope: &Scope,
        state: &str,
        name: &str,
    ) -> Option<Vec<Arc<FunctionDecl>>> {
        let mut found = Vec::new();
        let mut scope = scope.clone();
        for _ in 0..MAX_CHAIN {
            let info = self.functions_info(&scope)?;
            for (_, export) in info
                .states
                .iter()
                .filter(|(declared, _)| declared.eq_ignore_ascii_case(state))
            {
                let state_scope = Scope {
                    package: Arc::clone(&scope.package),
                    export: *export,
                };
                found.extend(
                    self.functions_info(&state_scope)?
                        .functions
                        .iter()
                        .filter(|function| function.friendly_name.eq_ignore_ascii_case(name))
                        .cloned(),
                );
            }
            match self.superclass(&scope)? {
                Some(parent) => scope = parent,
                None => return Some(found),
            }
        }
        None
    }

    fn functions_info(&self, scope: &Scope) -> Option<Arc<FunctionsInfo>> {
        let key = (scope.package.name.to_lowercase(), scope.export);
        if let Some(info) = self.functions.get(&key) {
            return Some(info);
        }
        let info = Arc::new(self.read_functions_info(scope).ok()??);
        self.functions.insert(key, Arc::clone(&info));
        Some(info)
    }

    fn read_functions_info(&self, scope: &Scope) -> Result<Option<FunctionsInfo>> {
        let package = &scope.package;
        let Some(structure) = package.structure(scope.export)? else {
            return Ok(None);
        };
        let mut functions = Vec::new();
        let mut states = Vec::new();
        let mut child = structure.children;
        for _ in 0..package.exports().len() {
            let ObjectRef::Export(export) = child else {
                break;
            };
            let entry = &package.exports()[export];
            match package.class_name(entry) {
                "Function" => {
                    let (function, _) = package
                        .read_native::<crate::Function>(export, package.native_start(export)?)?;
                    let mut parameters = Vec::new();
                    let mut locals = Vec::new();
                    let mut param = function.structure.children;
                    for _ in 0..package.exports().len() {
                        let ObjectRef::Export(index) = param else {
                            break;
                        };
                        let decl = package.property_decl(index)?;
                        let declared = Arc::new(self.decl(package, index, &decl));
                        if decl.flags & CPF_PARM != 0 {
                            parameters.push(declared);
                        } else {
                            locals.push(declared);
                        }
                        param = decl.field.next;
                    }
                    functions.push(Arc::new(FunctionDecl {
                        name: package.name(entry.object_name).to_string(),
                        friendly_name: package
                            .name(function.structure.friendly_name.0 as usize)
                            .to_string(),
                        flags: function.flags,
                        native: function.native,
                        operator_precedence: function.operator_precedence,
                        parameters,
                        locals,
                        scope: Scope {
                            package: Arc::clone(package),
                            export,
                        },
                    }));
                    child = function.structure.field.next;
                }
                "State" => {
                    states.push((package.name(entry.object_name).to_string(), export));
                    child = package.next_field(export)?;
                }
                _ => child = package.next_field(export)?,
            }
        }
        Ok(Some(FunctionsInfo { functions, states }))
    }

    /// A property's declaration, with its type resolved.
    fn decl(&self, package: &Arc<Package>, export: usize, decl: &crate::PropertyDecl) -> Decl {
        Decl {
            name: package
                .name(package.exports()[export].object_name)
                .to_string(),
            array_dim: decl.array_dim,
            flags: decl.flags,
            category: package.name(decl.category.0 as usize).to_string(),
            comment: decl.comment.clone().map(|comment| comment.text()),
            ty: self.type_of(package, &decl.kind, 0),
        }
    }

    /// The superclass of a class or struct: `Some(None)` if it has none,
    /// `None` if it can't be read or its superclass can't be found.
    pub fn superclass(&self, scope: &Scope) -> Option<Option<Scope>> {
        self.struct_info(scope)?.super_scope.clone()
    }

    fn struct_info(&self, scope: &Scope) -> Option<Arc<StructInfo>> {
        let key = (scope.package.name.to_lowercase(), scope.export);
        if let Some(info) = self.structs.get(&key) {
            return Some(info);
        }
        let info = Arc::new(self.read_struct_info(scope).ok()??);
        self.structs.insert(key, Arc::clone(&info));
        Some(info)
    }

    fn read_struct_info(&self, scope: &Scope) -> Result<Option<StructInfo>> {
        let package = &scope.package;
        let Some(structure) = package.structure(scope.export)? else {
            return Ok(None);
        };
        let super_scope = match structure.field.super_field {
            ObjectRef::Null => Some(None),
            parent => self.resolve(package, parent).map(Some),
        };
        let mut properties = Vec::new();
        let mut child = structure.children;
        for _ in 0..package.exports().len() {
            let ObjectRef::Export(export) = child else {
                break;
            };
            let class = package.class_name(&package.exports()[export]);
            if PropertyKind::of_class(class).is_some() {
                let decl = package.property_decl(export)?;
                properties.push(Arc::new(self.decl(package, export, &decl)));
                child = decl.field.next;
            } else {
                child = package.next_field(export)?;
            }
        }
        Ok(Some(StructInfo {
            properties,
            super_scope,
        }))
    }

    /// A declaration's type, with its inner properties and struct resolved.
    fn type_of(&self, package: &Arc<Package>, kind: &PropertyKind, depth: usize) -> Type {
        let inner = |inner: ObjectRef| -> Type {
            if depth > MAX_CHAIN {
                return Type::Unknown;
            }
            let Some(scope) = self.resolve(package, inner) else {
                return Type::Unknown;
            };
            match scope.package.property_decl(scope.export) {
                Ok(decl) => self.type_of(&scope.package, &decl.kind, depth + 1),
                Err(_) => Type::Unknown,
            }
        };
        match kind {
            PropertyKind::Byte { enumeration } => Type::Byte(self.resolve(package, *enumeration)),
            PropertyKind::Int => Type::Int,
            PropertyKind::Bool => Type::Bool,
            PropertyKind::Float => Type::Float,
            PropertyKind::Object { class } => Type::Object {
                class: package.full_path(*class),
                meta_class: None,
            },
            PropertyKind::Class { class, meta_class } => Type::Object {
                class: package.full_path(*class),
                meta_class: package.full_path(*meta_class),
            },
            PropertyKind::Name => Type::Name,
            PropertyKind::Str => Type::Str,
            PropertyKind::Delegate { .. } => Type::Delegate,
            PropertyKind::Pointer => Type::Pointer,
            PropertyKind::Map { .. } => Type::Map,
            PropertyKind::Array { inner: i } => Type::Array(Box::new(inner(*i))),
            PropertyKind::FixedArray { inner: i, count } => {
                Type::FixedArray(Box::new(inner(*i)), *count)
            }
            PropertyKind::Struct { structure } => Type::Struct(
                package
                    .object_name(*structure)
                    .unwrap_or_default()
                    .to_string(),
                self.resolve(package, *structure).map(StructRef::Script),
            ),
        }
    }
}

/// The name of the package that defines an export's class
/// (`GetExportClassPackage`): `Core` for a class, whose class is
/// `Core.Class`.
fn class_package_name(package: &Package, export: usize) -> &str {
    match package.exports()[export].class {
        ObjectRef::Null => "Core",
        ObjectRef::Export(_) => &package.name,
        class @ ObjectRef::Import(_) => {
            let top = package.top_level(class);
            package.object_name(top).expect("an import")
        }
    }
}
