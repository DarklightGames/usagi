//! Building a package from source: the objects UCC makes for each class
//! (`UnScrCom.cpp`'s first pass) written as exports with
//! [`PackageEditor`].
//!
//! A class's declarations are looked up in compiled packages, so the
//! package being built is registered with [`Packages`] as it grows: a class
//! is added, the package is written and read back, and the classes after it
//! can extend it and name its structs, as UCC finds them in the objects it
//! has made. What an export refers to by index is fixed once it's added, so
//! each record is kept in a [`Slot`] that is filled in when what it refers
//! to exists (a class's children, the next field in a list).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use usagi_core::ast::{Program, ProgramStatement, Type};
use usagi_pkg::archive::{FString, NameRef, SaveHooks, Saver, Serialize};
use usagi_pkg::script::Expr;
use usagi_pkg::{
    Class, Const, Enum, Field as PkgField, Guid, ObjectFlags, ObjectRef, PackageEditor, Packages,
    PropertyDecl, PropertyKind, Reorder, Scope, State, Struct, TextBuffer,
};

use crate::declare::{
    CPF_AUTOMATED, CPF_EDIT_INLINE, CPF_EXPORT_OBJECT, CPF_NATIVE, ParentClass, VarType,
    VariableHeader, class_header, const_header, enum_tags, function_header, struct_has_flag,
    struct_header, struct_parent, type_has_flag, variable_headers,
};
use crate::defaults::DefaultSlot;
use crate::env::{Env, Field};
use crate::{Result, bail};

mod execs;
mod fonts;
mod textures;

/// `RF_Public | RF_LoadForClient | RF_LoadForServer | RF_LoadForEdit`
/// (`Core/Inc/UnObjBas.h`): the flags of most things a class declares.
const CPF_NET: u32 = 0x0000_0020;
const FUNC_NET: u32 = 0x0000_0040;
const FUNC_NET_RELIABLE: u32 = 0x0000_0080;
const OBJECT_FLAGS: u32 = 0x0007_0004;
/// `RF_PerObjectLocalized`.
const RF_PER_OBJECT_LOCALIZED: u32 = 0x0000_0100;
/// `RF_Final`: set for a private variable, which isn't public.
const RF_FINAL: u32 = 0x0000_0080;
/// `RF_Protected`.
const RF_PROTECTED: u32 = 0x0000_0800;
/// `RF_Public`.
const RF_PUBLIC: u32 = 0x0000_0004;
/// `RF_Native`.
const RF_NATIVE: u32 = 0x0400_0000;
/// A class: `RF_Public | RF_Standalone | RF_LoadFor*`.
const CLASS_OBJECT_FLAGS: u32 = 0x000F_0004;
/// The `ScriptText` of a class.
const TEXT_OBJECT_FLAGS: u32 = 0x0034_0000;
/// `CPF_NeedCtorLink`.
const CPF_NEED_CTOR_LINK: u32 = 0x0040_0000;

/// A class's source, parsed.
pub struct Source {
    /// The file it was read from, for messages.
    pub path: std::path::PathBuf,
    pub text: String,
    pub program: Program,
}

impl Source {
    /// The line of byte `offset` in the text, from 1.
    fn line(&self, offset: usize) -> usize {
        let before = &self.text.as_bytes()[..offset.min(self.text.len())];
        before.iter().filter(|&&b| b == b'\n').count() + 1
    }

    /// The line of the first statement that `is` picks, or of the class's
    /// declaration (line 1 if it has none).
    fn line_of(&self, is: impl Fn(&ProgramStatement) -> bool) -> usize {
        let class = |s: &ProgramStatement| matches!(s, ProgramStatement::ClassDeclaration(_));
        let statements = &self.program.statements;
        statements
            .iter()
            .find(|s| is(&s.data))
            .or_else(|| statements.iter().find(|s| class(&s.data)))
            .map_or(1, |s| self.line(s.span.start))
    }

    /// The error in this file, at `line` if it has no line yet.
    fn locate(&self, line: usize) -> impl Fn(crate::CompileError) -> crate::CompileError + '_ {
        move |e| e.at(&self.path, line)
    }

    /// The error in this file, at the class's declaration if it has no line
    /// yet.
    fn locate_in_class(&self) -> impl Fn(crate::CompileError) -> crate::CompileError + '_ {
        self.locate(self.line_of(|_| false))
    }
}

/// A record that's written when the package is, and can be changed until
/// then. Its generation counts the times it may have been changed, so that
/// what was written from it can be kept until it is.
struct Slot<T>(Arc<SlotInner<T>>);

struct SlotInner<T> {
    record: Mutex<T>,
    /// Read without the lock, as `snapshot` asks exports' versions.
    generation: std::sync::atomic::AtomicU64,
    /// The editor's changes, told when the record changes, and the export.
    tracker: std::sync::OnceLock<(Arc<usagi_pkg::Changes>, usize)>,
}

impl<T> Clone for Slot<T> {
    fn clone(&self) -> Self {
        Slot(Arc::clone(&self.0))
    }
}

impl<T> Slot<T> {
    fn new(record: T) -> Self {
        Slot(Arc::new(SlotInner {
            record: Mutex::new(record),
            generation: std::sync::atomic::AtomicU64::new(0),
            tracker: std::sync::OnceLock::new(),
        }))
    }

    /// Tells `changes` that export `export` changed whenever the record does.
    fn track(&self, changes: &Arc<usagi_pkg::Changes>, export: usize) {
        let _ = self.0.tracker.set((Arc::clone(changes), export));
    }

    fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        let mut guard = self.0.record.lock().expect("lock");
        self.0
            .generation
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if let Some((changes, export)) = self.0.tracker.get() {
            changes.mark(*export);
        }
        f(&mut guard)
    }

    /// The record, unchanged, with its generation.
    fn read<R>(&self, f: impl FnOnce(&T, u64) -> R) -> R {
        let guard = self.0.record.lock().expect("lock");
        f(&guard, self.generation())
    }

    /// The times the record may have been changed.
    fn generation(&self) -> u64 {
        self.0.generation.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// A record with a `UField`'s link to the next field.
trait Linked {
    fn field(&mut self) -> &mut PkgField;
    /// What a replication definition does to it.
    fn replicate(&mut self, _offset: u16, _reliable: bool) {}
}

impl Linked for PropertyDecl {
    fn field(&mut self) -> &mut PkgField {
        &mut self.field
    }
    fn replicate(&mut self, offset: u16, _reliable: bool) {
        self.flags |= CPF_NET;
        self.rep_offset = Some(offset);
    }
}
impl Linked for usagi_pkg::Function {
    fn field(&mut self) -> &mut PkgField {
        &mut self.structure.field
    }
    fn replicate(&mut self, offset: u16, reliable: bool) {
        self.flags |= FUNC_NET | if reliable { FUNC_NET_RELIABLE } else { 0 };
        self.rep_offset = Some(offset);
    }
}
impl Linked for State {
    fn field(&mut self) -> &mut PkgField {
        &mut self.structure.field
    }
}
impl Linked for Struct {
    fn field(&mut self) -> &mut PkgField {
        &mut self.field
    }
}
impl Linked for Enum {
    fn field(&mut self) -> &mut PkgField {
        &mut self.field
    }
}
impl Linked for Const {
    fn field(&mut self) -> &mut PkgField {
        &mut self.field
    }
}

/// A field that's been added: where it is, and how to set the field after
/// it.
#[derive(Clone)]
struct Added {
    object: ObjectRef,
    /// Whether it's a property (the first variable of a struct goes first;
    /// the rest follow the last one).
    property: bool,
    /// Its name, and whether it's a function.
    name: String,
    function: bool,
    set_next: Arc<dyn Fn(ObjectRef) + Send + Sync>,
    /// Makes it replicated, with the offset of its condition and whether
    /// it's reliable.
    replicate: Arc<dyn Fn(u16, bool) + Send + Sync>,
}

/// Makes the fields of a list follow one another.
fn chain(list: &[Added]) {
    for pair in list.windows(2) {
        (pair[0].set_next)(pair[1].object);
    }
}

/// The `Begin Object` blocks that are saved: those the class's defaults
/// refer to, directly or through another saved block. UCC saves only the
/// objects reachable from the class's defaults (`SavePackage` tags what its
/// serialization reaches), so a block nothing refers to (or one whose name
/// points into another class) isn't made.
fn referenced_subobjects(
    parsed: &usagi_runtime::import::DefaultProperties,
    package: &str,
    class: &str,
) -> Vec<usagi_runtime::import::Subobject> {
    let refers = |value: &str, name: &str| -> bool {
        let lower = value.to_lowercase();
        let (name, class, package) = (
            name.to_lowercase(),
            class.to_lowercase(),
            package.to_lowercase(),
        );
        let word = |c: char| c.is_alphanumeric() || c == '_' || c == '.';
        let mut from = 0;
        while let Some(at) = lower[from..].find(&name) {
            let start = from + at;
            let end = start + name.len();
            from = end;
            if lower[end..].chars().next().is_some_and(word) {
                continue;
            }
            let head: String = lower[..start]
                .chars()
                .rev()
                .take_while(|&c| word(c))
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            // Qualified by the class, or by this package, which has no such
            // object but this one; another package's is that package's.
            let last = head.trim_end_matches('.').rsplit('.').next();
            if head.is_empty() || last == Some(&class) || last == Some(&package) {
                return true;
            }
        }
        false
    };
    let mut saved = vec![false; parsed.subobjects.len()];
    loop {
        let mut changed = false;
        for (i, sub) in parsed.subobjects.iter().enumerate() {
            let Some(name) = sub.name.as_deref() else {
                continue;
            };
            if saved[i] {
                continue;
            }
            let from_class = parsed.assignments.iter().any(|a| refers(&a.value, name));
            let from_saved =
                parsed.subobjects.iter().zip(&saved).any(|(other, &on)| {
                    on && other.assignments.iter().any(|a| refers(&a.value, name))
                });
            if from_class || from_saved {
                saved[i] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    parsed
        .subobjects
        .iter()
        .zip(saved)
        .filter(|(_, on)| *on)
        .map(|(sub, _)| sub.clone())
        .collect()
}

/// Links a class's fields and makes them its children.
fn relink(fields: &[Added], record: &Slot<Class>) {
    chain(fields);
    let first = fields.first().map_or(ObjectRef::Null, |a| a.object);
    record.with(|c| c.state.structure.children = first);
}

/// A function whose code is still to be compiled.
struct FnWork<'a> {
    added: Added,
    slot: Slot<usagi_pkg::Function>,
    declaration: &'a usagi_core::ast::FunctionDeclaration,
    /// Its parameters and return value, then its locals.
    children: Vec<Added>,
    /// The function it overrides.
    overridden: Option<Arc<usagi_pkg::FunctionDecl>>,
}

/// A state whose code is still to be compiled.
struct StateWork<'a> {
    slot: Slot<State>,
    /// The state's export.
    object: ObjectRef,
    /// The functions `ignores` made, with the function each intercepts.
    stubs: Vec<(Slot<usagi_pkg::Function>, Arc<usagi_pkg::FunctionDecl>)>,
    declaration: &'a usagi_core::ast::StateDeclaration,
    /// Its functions, the last declared first.
    functions: Vec<FnWork<'a>>,
}

/// A function or state of a class.
enum Item<'a> {
    Function(FnWork<'a>),
    State(StateWork<'a>),
}

/// What's left to do for a class once every class is declared: the second
/// pass.
struct ClassWork<'a> {
    source: &'a Source,
    object: ObjectRef,
    record: Slot<Class>,
    /// Its fields as linked, for replication.
    fields: Vec<Added>,
    /// Its functions and states, the last declared first (the order UCC
    /// compiles them in).
    items: Vec<Item<'a>>,
}

/// The package being built.
pub struct Builder<'a> {
    packages: Arc<Packages>,
    name: String,
    editor: PackageEditor,
    /// The package's objects by lowercase path.
    paths: HashMap<String, ObjectRef>,
    /// Whether what's in the editor is what `packages` has for the package.
    synced: bool,
    /// The files `OBJ LOAD` has merged into the package (see `merge_file`).
    merged: HashSet<String>,
    /// What UCC was doing when each export was made: the pass (0 for the
    /// classes, 1 for what they declare, 2 for the code) and the class.
    context: (u8, String),
    made: Vec<(u8, String)>,
    /// The classes' order in the files.
    file_order: HashMap<String, usize>,
    /// Where each class's `ScriptText` was made among them.
    text_order: HashMap<String, usize>,
    /// The classes' order in UCC's hierarchical passes.
    dfs_order: HashMap<String, usize>,
    /// The order UCC parses classes in (their declarations): as `dfs_order`,
    /// except that a class's `dependson` classes are parsed before it.
    parse_order: HashMap<String, usize>,
    /// What the exports' data does with the references it writes: counts
    /// them, or maps them to another order of the tables.
    hooks: Hooks,
    /// Whether something a type can name was added since the last write.
    types_dirty: bool,
    /// Compiled code not yet in its function's or state's record. Nothing
    /// looks code up, so it's put in only once every class is compiled
    /// (`place_code`): otherwise every `sync` would write all the code so
    /// far again, which grows with the square of the package.
    code: Vec<Box<dyn FnOnce() + Send>>,
    /// Each source's imported text (`import::class_text`), by the address
    /// of its text, and classes' script text checksums by lower case path:
    /// neither changes while the package is built.
    class_texts: Mutex<HashMap<usize, Arc<crate::import::ClassText>>>,
    /// Where UCC says code starts in each source, by the address of its
    /// text (`import::Positions`).
    positions: Mutex<HashMap<usize, Arc<crate::import::Positions>>>,
    script_crcs: Mutex<HashMap<String, u32>>,
    /// What `find_anywhere` found in other packages, which don't change.
    found_anywhere: HashMap<String, Option<String>>,
    /// Bumped when what every export's data depends on changes (the
    /// defaults, the hooks), so that the editor's snapshot makes it again.
    epoch: Arc<std::sync::atomic::AtomicU64>,
    /// What every `Env` of the build works out about the packages.
    env_cache: Arc<crate::env::EnvCache>,
    /// The exports whose records changed since the last snapshot.
    changes: Arc<usagi_pkg::Changes>,
    /// Where the defaults' lookups by load order are noted (see
    /// `with_queries`).
    queries: Option<crate::defaults::QueryLog>,
    /// Gets UCC's progress lines (see `with_progress`).
    progress: Option<Box<dyn FnMut(&str) + 'a>>,
    /// Whether a class that can't be built is left out (and said so on
    /// stderr), not an error: for sources that aren't what the packages
    /// were compiled from.
    lenient: bool,
    /// The build of UCC whose code is written.
    target: crate::Target,
    /// Classes (`package.class`, lower case) in the order UCC's global object
    /// array holds them, which orders a class's subclasses; what it doesn't
    /// name keeps the packages' order. See `with_global_order`.
    global_order: HashMap<String, usize>,
    /// Names and objects (by lower case path) in UCC's global tables' order.
    global_names: HashMap<String, usize>,
    /// The order classes' defaults were imported in.
    defaults_order: HashMap<String, usize>,
    global_objects: Arc<HashMap<String, usize>>,
    /// The `.ini` files that set loaded classes' config properties.
    config: Option<Arc<crate::defaults::Config>>,
    /// Constants declared inside a function, by export: the function.
    function_of: HashMap<usize, usize>,
    /// Constants made by the second pass (their function's code declares
    /// them after its first command), by export.
    late: std::collections::HashSet<usize>,
    /// Object properties made, with the class each holds.
    object_props: Vec<(Slot<PropertyDecl>, ObjectRef)>,
    /// A constant made with its function's declaration: the function (or
    /// state) of the class it follows in the class's children.
    anchored: HashMap<usize, ObjectRef>,
    /// Replication has been set since the package was last written.
    net_dirty: bool,
    /// Functions of this package whose replication flags the second pass has
    /// worked out, and those a class's replication names.
    net_done: std::collections::HashSet<usize>,
    replicated: std::collections::HashSet<usize>,
    /// The packages classes are looked for in, besides this one.
    visible: Vec<String>,
    /// Packages `#exec OBJ LOAD` loaded: a bare name in code finds objects
    /// in them too, as in `visible` (see `with_obj_loaded`).
    obj_loaded: Vec<String>,
    /// The package's folder, which the files `#exec` lines import are found
    /// in (see `with_folder`).
    folder: Option<std::path::PathBuf>,
    /// The number the next palette `TEXTURE IMPORT` makes is named with
    /// (see `with_palettes`).
    palettes: u32,
    /// The palettes `TEXTURE IMPORT` made: their outer, colours and object.
    made_palettes: Vec<(ObjectRef, Vec<usagi_pkg::Color>, ObjectRef)>,
    /// The fonts `NEW TrueTypeFontFactory` draws with.
    fonts: Option<Arc<usagi_io::FontLibrary>>,
    classes: std::collections::HashSet<String>,
    /// The classes' second passes, in the order they were declared.
    work: Vec<ClassWork<'a>>,
    /// The source of each class of the package, by lowercase name.
    sources: HashMap<String, &'a Source>,
    /// The classes whose declarations haven't been made yet, by lowercase
    /// name.
    todo: HashMap<String, (&'a Source, ObjectRef, Slot<Class>)>,
    /// The paths of the objects of other packages, by package: lowercase
    /// path to the export's index.
    others: HashMap<String, Arc<usagi_pkg::ExportIndex>>,
    /// The package names a class of another package and its superclasses
    /// give a stub's package imports, in order, by the class's package (kept
    /// so that the address isn't reused) and export.
    chains: HashMap<(usize, usize), Chain>,
    /// The paths in each of `others`, by the last name in them.
    others_by_name: HashMap<String, Arc<HashMap<String, Vec<String>>>>,
    /// The class of the object being looked for, which tells apart objects
    /// of one name (a mesh and its animation).
    class_hint: Option<String>,
    by_path: HashMap<String, HashMap<String, Vec<usize>>>,
    /// The default properties of each class, by lowercase name.
    default_slots: HashMap<String, DefaultSlot>,
}

impl<'a> Builder<'a> {
    /// Starts a package named `name` in the format of the game's own: its
    /// file tag and versions are `Core`'s. `visible` lists the packages its
    /// classes may name, those compiled before it.
    pub fn new(packages: Arc<Packages>, name: &str, visible: Vec<String>) -> Result<Builder<'a>> {
        let core = match packages.get("Core") {
            Some(core) => core,
            None => bail!("There's no Core package to take the file format from"),
        };
        let summary = &core.summary;
        let mut editor = PackageEditor::create(
            name,
            summary.tag,
            summary.version(),
            summary.licensee_version(),
        )
        .map_err(|e| crate::CompileError::new(e.to_string()))?;
        let changes = editor.track_changes();
        Ok(Builder {
            packages,
            name: name.to_string(),
            editor,
            paths: HashMap::new(),
            synced: false,
            merged: HashSet::new(),
            context: (0, String::new()),
            made: Vec::new(),
            file_order: HashMap::new(),
            text_order: HashMap::new(),
            dfs_order: HashMap::new(),
            parse_order: HashMap::new(),
            hooks: Arc::new(Mutex::new(None)),
            types_dirty: true,
            code: Vec::new(),
            class_texts: Mutex::default(),
            positions: Mutex::default(),
            script_crcs: Mutex::default(),
            found_anywhere: HashMap::new(),
            progress: None,
            env_cache: Arc::default(),
            changes,
            queries: None,
            epoch: Arc::default(),
            lenient: false,
            target: crate::Target::default(),
            global_order: HashMap::new(),
            global_names: HashMap::new(),
            defaults_order: HashMap::new(),
            global_objects: Arc::default(),
            config: None,
            function_of: HashMap::new(),
            late: Default::default(),
            object_props: Vec::new(),
            anchored: HashMap::new(),
            net_dirty: false,
            net_done: Default::default(),
            replicated: Default::default(),
            visible,
            obj_loaded: Vec::new(),
            folder: None,
            palettes: 0,
            made_palettes: Vec::new(),
            fonts: None,
            classes: std::collections::HashSet::new(),
            work: Vec::new(),
            sources: HashMap::new(),
            todo: HashMap::new(),
            others: HashMap::new(),
            chains: HashMap::new(),
            others_by_name: HashMap::new(),
            class_hint: None,
            by_path: HashMap::new(),
            default_slots: HashMap::new(),
        })
    }

    /// The package, as the editor has it.
    pub fn editor(&self) -> &PackageEditor {
        &self.editor
    }

    /// The packages `#exec OBJ LOAD` lines loaded, first loaded first. UCC
    /// finds a bare name in code (`Font'SmallFont'`) among every object it
    /// has loaded (`StaticFindObject` with `ANY_PACKAGE`), these included;
    /// they were loaded after the packages the package can see.
    pub fn with_obj_loaded(mut self, packages: Vec<String>) -> Self {
        self.obj_loaded = packages;
        self
    }

    /// The number the first palette `#exec TEXTURE IMPORT` makes is named
    /// with (`Palette<N>`): UCC names a new palette by a count of the
    /// palettes made since it started, those of the packages compiled
    /// before this one included (`MakeUniqueObjectName`'s `ClassUnique`).
    pub fn with_palettes(mut self, first: u32) -> Self {
        self.palettes = first;
        self
    }

    /// The fonts `#exec NEW TrueTypeFontFactory` finds its `FontName` in
    /// (without them, it's an error).
    pub fn with_fonts(mut self, fonts: Arc<usagi_io::FontLibrary>) -> Self {
        self.fonts = Some(fonts);
        self
    }

    /// The package's folder (`<game>/<Package>`, which `Classes` is in): a
    /// file an `#exec` line imports is found from it, as UCC compiles a
    /// class in `..\<Package>` (`UnScrCom.cpp:6638`). Without it, a line
    /// that imports a file is an error.
    pub fn with_folder(mut self, folder: std::path::PathBuf) -> Self {
        self.folder = Some(folder);
        self
    }

    /// Leaves out the classes that can't be built, instead of failing.
    /// Orders classes as UCC's global object array did (its native classes
    /// and the order packages were loaded in aren't derived yet): a list of
    /// `package.class` paths, first made first. Only affects the order
    /// objects are made in.
    pub fn with_global_order(mut self, paths: impl IntoIterator<Item = String>) -> Self {
        self.global_order = paths
            .into_iter()
            .enumerate()
            .map(|(i, p)| (p.to_lowercase(), i))
            .collect();
        self
    }

    /// The game's `.ini` files, which give config properties their values in
    /// the classes UCC loaded from packages (the ones named in `loaded`),
    /// as `UObject::LoadConfig` does.
    pub fn with_config(
        mut self,
        system: Option<usagi_runtime::ini::Ini>,
        user: Option<usagi_runtime::ini::Ini>,
        loaded: impl IntoIterator<Item = String>,
    ) -> Self {
        self.config = Some(Arc::new(crate::defaults::Config {
            system,
            user,
            loaded: loaded.into_iter().map(|p| p.to_lowercase()).collect(),
        }));
        self
    }

    /// Orders the names and imports as UCC's global name table and object
    /// array did, as `with_global_order` does for classes: the names, and the
    /// objects by path, first made first. The tables' sort starts from this
    /// order, so it settles the order of equal counts.
    pub fn with_global_tables(
        mut self,
        names: impl IntoIterator<Item = String>,
        objects: impl IntoIterator<Item = String>,
    ) -> Self {
        let index = |list: Vec<String>| -> HashMap<String, usize> {
            let mut map = HashMap::new();
            for (i, item) in list.into_iter().enumerate() {
                map.entry(item.to_lowercase()).or_insert(i);
            }
            map
        };
        self.global_names = index(names.into_iter().collect());
        self.global_objects = Arc::new(index(objects.into_iter().collect()));
        self
    }

    /// Notes in `queries` each lookup of an object by its name among the
    /// packages loaded so far, whose answer depends on what was loaded
    /// before (see `Make`'s cache).
    pub(crate) fn with_queries(mut self, queries: crate::defaults::QueryLog) -> Self {
        self.queries = Some(queries);
        self
    }

    pub fn lenient(mut self) -> Self {
        self.lenient = true;
        self
    }

    /// Writes the code `target` writes (default: 3369's).
    pub fn with_target(mut self, target: crate::Target) -> Self {
        self.target = target;
        self
    }

    /// Calls `progress` with the lines UCC prints for each class as it
    /// makes a package: `Parsing <Class>` as its declarations are made,
    /// `Compiling <Class>` as its code is, and `Importing Defaults for
    /// <Class>` as its defaults are.
    pub fn with_progress(mut self, progress: impl FnMut(&str) + 'a) -> Self {
        self.progress = Some(Box::new(progress));
        self
    }

    fn bump_epoch(&self) {
        self.epoch
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.changes.mark_all();
    }

    fn report(&mut self, line: &str) {
        if let Some(progress) = &mut self.progress {
            progress(line);
        }
    }

    /// Builds the package: each class's objects, a class after the one it
    /// extends.
    pub fn build(mut self, sources: &'a [Source]) -> Result<PackageEditor> {
        // The classes are all there before what they declare is, as UCC's
        // objects are, so that a class can name any other.
        // UCC imports the files in order (`UClassFactoryUC::
        // FactoryCreateText`): a class, then its superclass if that's a
        // class of the package not made yet (a stub, which the superclass's
        // own file then fills in where it is), then its `ScriptText`.
        self.prepare_texts(sources);
        let mine: std::collections::HashSet<String> = sources
            .iter()
            .filter_map(class_name_of)
            .map(|n| n.to_lowercase())
            .collect();
        let mut at = 0;
        for source in sources {
            let Some(name) = class_name_of(source) else {
                continue;
            };
            let name = name.to_lowercase();
            if !self.file_order.contains_key(&name) {
                self.file_order.insert(name.clone(), at);
                at += 1;
            }
            if let Some(parent) = parent_name(source).map(|p| p.to_lowercase())
                && mine.contains(&parent)
                && !self.file_order.contains_key(&parent)
            {
                self.file_order.insert(parent, at);
                at += 1;
            }
            self.text_order.insert(name, at);
            at += 1;
        }
        self.dfs_order = self.class_dfs(sources);
        self.parse_order = self.parse_dfs(sources);
        let mut stubs = Vec::new();
        let mut pending: Vec<&'a Source> = sources.iter().collect();
        while !pending.is_empty() {
            let before = pending.len();
            let mut rest = Vec::new();
            for source in pending {
                let parent = parent_name(source);
                let waits = parent.as_ref().is_some_and(|p| {
                    !self.classes.contains(&p.to_lowercase()) && sources_named(sources, p)
                });
                if waits {
                    rest.push(source);
                } else {
                    stubs.push((source, self.stub(source)?));
                }
            }
            if rest.len() == before {
                bail!("Classes extend each other in a circle");
            }
            pending = rest;
        }
        for (source, (object, record)) in &stubs {
            if let Some(name) = class_name_of(source) {
                self.todo
                    .insert(name.to_lowercase(), (*source, *object, record.clone()));
            }
        }
        for (source, _) in &stubs {
            if let Some(name) = class_name_of(source) {
                self.sources.insert(name.to_lowercase(), *source);
            }
        }
        // Each class after the one it extends, then its subclasses, as UCC
        // parses them.
        let mut in_order: Vec<(usize, &'a Source)> = stubs
            .iter()
            .map(|(source, _)| {
                let rank = class_name_of(source)
                    .and_then(|n| self.parse_order.get(&n.to_lowercase()).copied())
                    .unwrap_or(usize::MAX);
                (rank, *source)
            })
            .collect();
        in_order.sort_by_key(|(rank, _)| *rank);
        for (_, source) in &in_order {
            let Some(name) = class_name_of(source) else {
                continue;
            };
            // It may have been declared already, for another class.
            if let Some((source, object, record)) = self.todo.remove(&name.to_lowercase()) {
                let name_of = class_name_of(source).unwrap_or_default();
                if let Err(e) = self.declarations(source, object, &record) {
                    if !self.lenient {
                        return Err(e);
                    }
                    eprintln!("left out {name_of}: {e}");
                    self.synced = false;
                }
            }
        }
        // The second pass: the code, each class after the other.
        let mut work = std::mem::take(&mut self.work);
        work.sort_by_key(|class| {
            class_name_of(class.source)
                .and_then(|n| self.dfs_order.get(&n.to_lowercase()).copied())
                .unwrap_or(usize::MAX)
        });
        let classes: Vec<(&'a Source, ObjectRef)> = work
            .iter()
            .map(|class| (class.source, class.object))
            .collect();
        for mut class in work {
            let object = class.object;
            let class_name = class_name_of(class.source).unwrap_or_default();
            self.report(&format!("Compiling {class_name}"));
            self.context = (2, class_name.to_lowercase());
            if let Err(e) = self.second_pass(&mut class) {
                let path = self.editor_path(object);
                let e = (class.source.locate_in_class())(e);
                if !self.lenient {
                    return Err(e);
                }
                eprintln!("left out the code of {path}: {e}");
                self.synced = false;
            }
        }
        if let Err(e) = self.build_defaults(&classes) {
            if !self.lenient {
                return Err(e);
            }
            eprintln!("left out the defaults: {e}");
        }
        self.auto_instance_properties()?;
        self.place_code();
        self.sort_tables()?;
        Ok(self.editor)
    }

    /// Puts the compiled code in the records, for the tables' sort and the
    /// package to write.
    fn place_code(&mut self) {
        for place in self.code.drain(..) {
            place();
        }
        self.synced = false;
    }

    /// Saving an object property whose class is auto-instanced makes it
    /// editable inline and exportable (`UObjectProperty::Serialize`, where
    /// the class is finished): done to every one made, once all the classes'
    /// flags are final.
    fn auto_instance_properties(&mut self) -> Result<()> {
        self.synced = false;
        let env = self.env()?;
        let properties = std::mem::take(&mut self.object_props);
        for (slot, class) in &properties {
            let path = self.editor_path(*class);
            let Ok(scope) = env.class(&path) else {
                continue;
            };
            let auto = scope
                .package
                .class(scope.export)
                .is_ok_and(|(c, _)| c.flags & 0x0020_0000 != 0);
            if auto {
                slot.with(|p| p.flags |= CPF_EDIT_INLINE | CPF_EXPORT_OBJECT);
            }
        }
        self.object_props = properties;
        Ok(())
    }

    /// The tags with the indexes of their names, adding the names.
    fn fill(&mut self, list: Vec<usagi_pkg::Property>) -> crate::defaults::DefaultTags {
        let mut seen = Vec::new();
        crate::defaults::map_tags(
            &list,
            &mut |n| {
                seen.push(n.to_string());
                0
            },
            &mut |o| o,
        );
        let mut names = HashMap::new();
        for n in seen {
            let reference = self.name_ref(&n);
            names.insert(n.to_lowercase(), reference);
        }
        crate::defaults::DefaultTags { tags: list, names }
    }

    /// A `Begin Object` block of a class's `defaultproperties`: an object
    /// of the class `sub` names, in the class, saved with what differs from
    /// its class's defaults (`ImportProperties` makes it with the compiled
    /// class as its outer).
    fn build_subobject(
        &mut self,
        defaults: &usagi_runtime::Defaults<crate::defaults::Building>,
        scope: &Scope,
        outer: ObjectRef,
        sub: &usagi_runtime::import::Subobject,
    ) -> Result<()> {
        let (Some(class_name), Some(name)) = (&sub.class, &sub.name) else {
            bail!("a subobject needs a class and a name");
        };
        let building = defaults.source();
        let class = building.env.find_class_by_name(scope, class_name)?;
        let Some(base) = defaults.of(&class) else {
            bail!("the defaults of {class_name} can't be worked out");
        };
        let mut values = usagi_runtime::Values::inherit(Arc::clone(base.layout()), &base);
        // A delegate the class's defaults bind to the default object is
        // bound to the object made from it (the copy moves what refers to the
        // archetype to the copy).
        {
            let class_path = building.env.path(&class);
            let mut ancestors = vec![class_path.to_lowercase()];
            let mut up = usagi_runtime::ClassSource::parent(&building.compiled, &class).flatten();
            while let Some(scope) = up {
                ancestors.push(building.env.path(&scope).to_lowercase());
                up = usagi_runtime::ClassSource::parent(&building.compiled, &scope).flatten();
            }
            let own = format!("{}.{}", self.editor_path(outer), name);
            let layout = Arc::clone(values.layout());
            for (p, property) in layout.properties().iter().enumerate() {
                if !matches!(property.ty, usagi_runtime::Type::Delegate) {
                    continue;
                }
                for index in 0..property.array_dim {
                    if let Some(usagi_runtime::Value::Delegate {
                        object: Some(o),
                        function,
                    }) = values.get(p, index).cloned()
                        && ancestors.contains(&o.path.to_lowercase())
                    {
                        values.set(
                            p,
                            index,
                            usagi_runtime::Value::Delegate {
                                object: Some(usagi_runtime::ObjectPath::new(
                                    class_path.clone(),
                                    own.clone(),
                                )),
                                function,
                            },
                        );
                    }
                }
            }
        }
        // A bare delegate function is the outer class's (`InParent`).
        let outer_name = building.env.path(scope);
        let outer_name = outer_name.rsplit('.').next().unwrap_or_default();
        building.import(scope, outer_name, &sub.assignments, &mut values);
        // The block may name itself (`OnPreDraw=Name.Function`): it's the
        // next export.
        let own = format!("{}.{}", self.editor_path(outer), name).to_lowercase();
        let next = ObjectRef::Export(self.editor.exports().len());
        let list = crate::defaults::tags(&values, Some(&base), &mut |path| {
            if path.path.to_lowercase() == own {
                return Ok(next);
            }
            self.object_of(&path.class, &path.path)
        })?;
        let class_ref = self.object(&building.env.path(&class))?;
        // A block of a localized class is localized by its own name
        // (`UEditorEngine::ImportObject`'s `RF_PerObjectLocalized`).
        let localized = class
            .package
            .class(class.export)
            .is_ok_and(|(c, _)| c.flags & crate::declare::CLASS_LOCALIZED != 0);
        let flags = OBJECT_FLAGS
            | if localized {
                RF_PER_OBJECT_LOCALIZED
            } else {
                0
            };
        let filled = self.fill(list);
        let slot: DefaultSlot = Arc::new(Mutex::new(filled));
        let hooks = Arc::clone(&self.hooks);
        let object = self
            .editor
            .add(class_ref, outer, name, ObjectFlags(flags), move |_| {
                let hooks = hooks.lock().expect("the hooks").clone();
                crate::defaults::serialize(&slot.lock().expect("the defaults"), hooks.as_ref())
            });
        self.made.push(self.context.clone());
        self.synced = false;
        let path = self.editor_path(object);
        self.paths.insert(path.to_lowercase(), object);
        Ok(())
    }

    /// Every class's default properties: its `defaultproperties`, imported
    /// over its superclass's defaults, and what differs from them saved as
    /// tagged properties after its record.
    fn build_defaults(&mut self, classes: &[(&'a Source, ObjectRef)]) -> Result<()> {
        use crate::defaults::{Building, tags};
        use usagi_runtime::import::DefaultProperties;
        use usagi_runtime::{CompiledClasses, Defaults};

        let env = self.env()?;
        let mut texts = HashMap::new();
        let mut order: Vec<(usize, String, Scope, ObjectRef)> = Vec::new();
        for (source, object) in classes {
            let Some(name) = class_name_of(source) else {
                continue;
            };
            let scope = env.class(&self.editor_path(*object))?;
            let text = source
                .program
                .statements
                .iter()
                .find_map(|s| match &s.data {
                    ProgramStatement::DefaultProperties(d) => Some(d.body.data.clone()),
                    _ => None,
                });
            let parsed = DefaultProperties::parse(text.as_deref().unwrap_or(""));
            let rank = self
                .dfs_order
                .get(&name.to_lowercase())
                .copied()
                .unwrap_or(usize::MAX);
            texts.insert(
                (scope.package.name.to_lowercase(), scope.export),
                (name.clone(), parsed),
            );
            order.push((rank, name, scope, *object));
        }
        order.sort_by_key(|(rank, ..)| *rank);
        // UCC imports a class's defaults after those of the classes whose
        // objects they make (`Begin Object`): when one hasn't been yet, the
        // class and its subclasses wait for another pass.
        let parents: HashMap<String, Option<String>> = classes
            .iter()
            .filter_map(|(source, _)| {
                Some((
                    class_name_of(source)?.to_lowercase(),
                    parent_name(source).map(|p| p.to_lowercase()),
                ))
            })
            .collect();
        let uses: HashMap<String, Vec<String>> = order
            .iter()
            .map(|(_, name, scope, _)| {
                let key = (scope.package.name.to_lowercase(), scope.export);
                let classes = texts
                    .get(&key)
                    .map(|(_, parsed): &(String, DefaultProperties)| {
                        parsed
                            .subobjects
                            .iter()
                            .filter_map(|s| s.class.as_deref())
                            .map(|c| c.rsplit('.').next().unwrap_or(c).to_lowercase())
                            .collect()
                    })
                    .unwrap_or_default();
                (name.to_lowercase(), classes)
            })
            .collect();
        let mut waiting: Vec<String> = order.iter().map(|(_, n, ..)| n.to_lowercase()).collect();
        let mut sequence: Vec<String> = Vec::new();
        while !waiting.is_empty() {
            let mut deferred: std::collections::HashSet<String> = Default::default();
            let mut progress = false;
            for name in waiting.clone() {
                let mut up = parents.get(&name).cloned().flatten();
                let mut skipped = false;
                while let Some(p) = up {
                    if deferred.contains(&p) {
                        skipped = true;
                        break;
                    }
                    up = parents.get(&p).cloned().flatten();
                }
                if skipped {
                    continue;
                }
                let blocked = uses[&name]
                    .iter()
                    .any(|c| *c != name && waiting.contains(c));
                if blocked {
                    deferred.insert(name);
                } else {
                    waiting.retain(|w| *w != name);
                    sequence.push(name);
                    progress = true;
                }
            }
            if !progress {
                // A circle: as it was.
                sequence.extend(waiting.drain(..));
            }
        }
        let place: HashMap<&String, usize> =
            sequence.iter().enumerate().map(|(i, n)| (n, i)).collect();
        order.sort_by_key(|(_, name, ..)| place[&name.to_lowercase()]);
        self.defaults_order = sequence
            .iter()
            .enumerate()
            .map(|(i, n)| (n.clone(), i))
            .collect();
        let defaults = Defaults::new(Building {
            compiled: CompiledClasses::new(Arc::clone(&self.packages)),
            env,
            texts,
            global_objects: (*self.global_objects).clone(),
            config: self.config.clone(),
            queries: self.queries.clone(),
        });
        for (_, name, scope, object) in order {
            self.report(&format!("Importing Defaults for {name}"));
            self.context = (3, name.to_lowercase());
            let key = (scope.package.name.to_lowercase(), scope.export);
            let subobjects = defaults
                .source()
                .texts
                .get(&key)
                .map(|(_, parsed)| referenced_subobjects(parsed, &self.name, &name))
                .unwrap_or_default();
            let mut failed = None;
            for sub in &subobjects {
                if let Err(e) = self.build_subobject(&defaults, &scope, object, sub) {
                    failed = Some(e);
                    break;
                }
            }
            let Some((values, parent)) = defaults.with_parent(&scope) else {
                bail!("{name}: the defaults can't be worked out");
            };
            let result = match failed {
                Some(e) => Err(e),
                None => tags(&values, parent.as_deref(), &mut |path| {
                    self.object_of(&path.class, &path.path)
                }),
            };
            let list = match result {
                Ok(list) => list,
                Err(e) if self.lenient => {
                    eprintln!("left out the defaults of {name}: {e}");
                    continue;
                }
                Err(e) => {
                    // At the class's `defaultproperties`.
                    let e = match self.sources.get(&name.to_lowercase()) {
                        Some(source) => {
                            let line = source
                                .line_of(|s| matches!(s, ProgramStatement::DefaultProperties(_)));
                            e.at(&source.path, line)
                        }
                        None => e.context(&name),
                    };
                    return Err(e);
                }
            };
            if list.is_empty() {
                continue;
            }
            let filled = self.fill(list);
            if let Some(slot) = self.default_slots.get(&name.to_lowercase()) {
                *slot.lock().expect("the defaults") = filled;
                self.bump_epoch();
            }
        }
        self.synced = false;
        Ok(())
    }

    /// The package as it was last written, which is enough when nothing it
    /// looks up was added since.
    fn env_stale(&self) -> Env {
        Env::with_visible(Arc::clone(&self.packages), self.visible.clone())
            .with_cache(Arc::clone(&self.env_cache))
            .with_recency(Arc::clone(&self.global_objects))
            .with_target(self.target)
    }

    /// The package as it is, if `fresh`; else as it was last written.
    fn env_if(&mut self, fresh: bool) -> Result<Env> {
        if fresh {
            self.types_dirty = false;
            self.env()
        } else {
            Ok(self.env_stale())
        }
    }

    /// The order UCC parses and compiles this package's classes in: from
    /// `Object` down, each class and then its subclasses, in the order the
    /// class objects were made (the other packages' classes, as they were
    /// loaded; then this package's, in its files' order).
    fn class_dfs(&self, sources: &[Source]) -> HashMap<String, usize> {
        let mut children: HashMap<String, Vec<(usize, String)>> = HashMap::new();
        let mut mine: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut packages: Vec<String> = self.visible.clone();
        packages.retain(|p| !p.eq_ignore_ascii_case(&self.name));
        for package in &packages {
            let Some(loaded) = self.packages.get(package) else {
                continue;
            };
            for (i, export) in loaded.exports().iter().enumerate() {
                if export.class != ObjectRef::Null {
                    continue;
                }
                let name = loaded.name(export.object_name).to_lowercase();
                let parent = loaded
                    .full_path(export.super_struct)
                    .and_then(|p| p.rsplit('.').next().map(str::to_lowercase));
                let _ = i;
                if let Some(parent) = parent {
                    let global = self
                        .global_order
                        .get(&format!("{}.{}", package.to_lowercase(), name))
                        .copied()
                        .unwrap_or(usize::MAX);
                    children.entry(parent).or_default().push((global, name));
                }
            }
        }
        for kids in children.values_mut() {
            kids.sort_by_key(|(global, _)| *global);
        }
        let mut children: HashMap<String, Vec<String>> = children
            .into_iter()
            .map(|(k, v)| (k, v.into_iter().map(|(_, n)| n).collect()))
            .collect();
        for source in sources {
            let (Some(name), parent) = (class_name_of(source), parent_name(source)) else {
                continue;
            };
            mine.insert(name.to_lowercase());
            if let Some(parent) = parent {
                children
                    .entry(parent.to_lowercase())
                    .or_default()
                    .push(name.to_lowercase());
            }
        }
        // This package's classes follow the others, in the order they were
        // made (a superclass named before its file is made first).
        for kids in children.values_mut() {
            kids.sort_by_key(|k| {
                mine.contains(k)
                    .then(|| self.file_order.get(k).copied().unwrap_or(usize::MAX))
            });
        }
        let mut order = HashMap::new();
        let mut stack = vec!["object".to_string()];
        let mut visited = std::collections::HashSet::new();
        while let Some(class) = stack.pop() {
            if !visited.insert(class.clone()) {
                continue;
            }
            if mine.contains(&class) {
                let at = order.len();
                order.insert(class.clone(), at);
            }
            if let Some(kids) = children.get(&class) {
                for kid in kids.iter().rev() {
                    stack.push(kid.clone());
                }
            }
        }
        // Whatever the tree didn't reach comes last, in the files' order.
        for source in sources {
            if let Some(name) = class_name_of(source) {
                let at = order.len();
                order.entry(name.to_lowercase()).or_insert(at);
            }
        }
        order
    }

    /// The order `ParseScripts` first-pass compiles this package's classes
    /// in (`Editor/Src/UnScrCom.cpp`): the depth-first walk of `class_dfs`,
    /// except that before a class its `dependson` classes are parsed, each
    /// with all its subclasses, and a class whose superclass isn't parsed
    /// yet parses that first.
    fn parse_dfs(&self, sources: &[Source]) -> HashMap<String, usize> {
        use usagi_core::ast::{ClassModifierType, Expression};
        let mut parent: HashMap<String, String> = HashMap::new();
        let mut depends: HashMap<String, Vec<String>> = HashMap::new();
        let mut children: HashMap<String, Vec<String>> = HashMap::new();
        // Every class by the walk's order (own classes in `dfs_order`, the
        // other packages' ahead of them are already parsed).
        let mut by_rank: Vec<(&String, &usize)> = self.dfs_order.iter().collect();
        by_rank.sort_by_key(|(_, r)| **r);
        for source in sources {
            let Some(name) = class_name_of(source).map(|n| n.to_lowercase()) else {
                continue;
            };
            if let Some(p) = parent_name(source) {
                parent.insert(name.clone(), p.to_lowercase());
            }
            let mut wanted = Vec::new();
            for statement in &source.program.statements {
                if let ProgramStatement::ClassDeclaration(c) = &statement.data {
                    for modifier in &c.modifiers {
                        if modifier.data.type_.data != ClassModifierType::DependsOn {
                            continue;
                        }
                        for argument in modifier
                            .data
                            .arguments
                            .iter()
                            .flat_map(|a| a.data.expressions.iter())
                        {
                            if let Some(Expression::Identifier(n)) =
                                argument.as_deref().map(|a| &a.data)
                            {
                                wanted.push(n.data.string.to_lowercase());
                            }
                        }
                    }
                }
            }
            depends.insert(name, wanted);
        }
        for (name, _) in &by_rank {
            if let Some(p) = parent.get(*name) {
                children.entry(p.clone()).or_default().push((*name).clone());
            }
        }
        struct Walk<'w> {
            parent: &'w HashMap<String, String>,
            depends: &'w HashMap<String, Vec<String>>,
            children: &'w HashMap<String, Vec<String>>,
            order: HashMap<String, usize>,
            started: std::collections::HashSet<String>,
        }
        impl Walk<'_> {
            fn parse(&mut self, class: &str) {
                if let Some(p) = self.parent.get(class)
                    && self.depends.contains_key(p)
                    && !self.order.contains_key(p)
                {
                    let p = p.clone();
                    self.parse(&p);
                    return;
                }
                if !self.order.contains_key(class) && self.started.insert(class.to_string()) {
                    for dependency in self.depends.get(class).cloned().unwrap_or_default() {
                        if self.depends.contains_key(&dependency) {
                            self.parse(&dependency);
                        }
                    }
                    let at = self.order.len();
                    self.order.insert(class.to_string(), at);
                }
                for kid in self.children.get(class).cloned().unwrap_or_default() {
                    self.parse(&kid);
                }
            }
        }
        let mut walk = Walk {
            parent: &parent,
            depends: &depends,
            children: &children,
            order: HashMap::new(),
            started: Default::default(),
        };
        // The walk starts at the roots of this package's classes: the
        // classes whose superclass is another package's, in `dfs_order`.
        for (name, _) in &by_rank {
            let outside = parent.get(*name).is_none_or(|p| !depends.contains_key(p));
            if outside {
                walk.parse(name);
            }
        }
        walk.order
    }

    /// The exports in the order UCC made them (and so iterates them): the
    /// classes in their files' order, then what each declares, class by
    /// class, then what the code adds, class by class.
    fn creation_order(&self) -> Vec<usize> {
        let rank = |(phase, class): &(u8, String)| -> usize {
            let table = if *phase == 0 {
                &self.file_order
            } else {
                &self.dfs_order
            };
            table.get(class).copied().unwrap_or(usize::MAX)
        };
        // A function's locals are made with its parameters, where UCC
        // parses its declaration (the code is compiled later): they come
        // right after the last of the function's other children.
        let exports = self.editor.exports();
        let is_property_class = |class: ObjectRef| -> bool {
            match class {
                ObjectRef::Import(k) => self.editor.names()[self.editor.imports()[k].object_name]
                    .name
                    .ends_with("Property"),
                _ => false,
            }
        };
        let mut last_child: HashMap<ObjectRef, usize> = HashMap::new();
        let mut by_name: HashMap<(ObjectRef, String), usize> = HashMap::new();
        for (i, export) in exports.iter().enumerate() {
            if self.made[i].0 == 1 {
                let name = self.editor.names()[export.object_name].name.to_lowercase();
                by_name.insert((export.outer, name.clone()), i);
                // A delegate's property is made with its function's
                // declaration, before the function's locals.
                if let Some(function) = name
                    .strip_prefix("__")
                    .and_then(|n| n.strip_suffix("__delegate"))
                    && let Some(&f) = by_name.get(&(export.outer, function.to_string()))
                {
                    let at = last_child.entry(ObjectRef::Export(f)).or_insert(i);
                    *at = (*at).max(i);
                    continue;
                }
                // A parameter's own property counts for the function.
                let group = match export.outer {
                    ObjectRef::Export(o) if is_property_class(exports[o].class) => exports[o].outer,
                    other => other,
                };
                let at = last_child.entry(group).or_insert(i);
                *at = (*at).max(i);
            }
        }
        // A local array's element property is made right after the array.
        let local_root = |mut i: usize| -> (usize, bool) {
            let mut nested = false;
            while self.made[i].0 == 2 {
                match exports[i].outer {
                    ObjectRef::Export(o) if self.made[o].0 == 2 => {
                        i = o;
                        nested = true;
                    }
                    _ => break,
                }
            }
            (i, nested)
        };
        let is_property = |p: usize| -> bool {
            match exports[p].class {
                ObjectRef::Import(k) => self.editor.names()[self.editor.imports()[k].object_name]
                    .name
                    .ends_with("Property"),
                _ => false,
            }
        };
        let key = |i: usize| -> (u8, usize, usize, u8, usize, u8, usize) {
            let (phase, _) = self.made[i];
            let class = rank(&self.made[i]);
            let parsed = self
                .parse_order
                .get(&self.made[i].1)
                .copied()
                .unwrap_or(class);
            match phase {
                0 => {
                    let table = if exports[i].class == ObjectRef::Null {
                        &self.file_order
                    } else {
                        &self.text_order
                    };
                    let at = table.get(&self.made[i].1).copied().unwrap_or(usize::MAX);
                    (0, at, i, 0, i, 0, i)
                }
                1 => (1, parsed, i, 0, i, 0, i),
                // What the defaults make comes after every declaration.
                3.. => (
                    3,
                    self.defaults_order
                        .get(&self.made[i].1)
                        .copied()
                        .unwrap_or(class),
                    i,
                    0,
                    i,
                    0,
                    i,
                ),
                2 if self.late.contains(&i) => (2, class, i, 0, i, 0, i),
                2 if matches!(exports[i].outer, ObjectRef::Export(p)
                    if self.made[p].0 == 1 && is_property(p)) =>
                {
                    // A parameter's or return value's own property, made
                    // with it.
                    let ObjectRef::Export(p) = exports[i].outer else {
                        unreachable!()
                    };
                    (1, parsed, p, 0, p, 1, i)
                }
                _ => {
                    let (root, nested) = local_root(i);
                    let outer = match self.function_of.get(&root) {
                        Some(&function) => ObjectRef::Export(function),
                        None => exports[root].outer,
                    };
                    let own = match outer {
                        ObjectRef::Export(f) => Some(f),
                        _ => None,
                    };
                    let tail = (u8::from(nested), i);
                    match last_child.get(&outer).copied().max(own) {
                        Some(anchor) => (1, parsed, anchor, 1, root, tail.0, tail.1),
                        None => (2, class, root, 0, root, tail.0, tail.1),
                    }
                }
            }
        };
        let mut order: Vec<usize> = (0..self.made.len()).collect();
        order.sort_by_key(|&i| key(i));
        order
    }

    /// Puts the tables in the order `UObject::SavePackage` leaves them: by
    /// how many times each name, import and export is used by what the
    /// exports hold (the more first), starting from the order they were
    /// made in and sorted by the C runtime's `qsort`.
    fn sort_tables(&mut self) -> Result<()> {
        // Every class export's class is `Core.Class`, so it is always imported.
        if self
            .editor
            .exports()
            .iter()
            .any(|e| e.class == ObjectRef::Null)
        {
            self.core("Class")?;
        }
        let counter = Arc::new(Counter::new(&self.editor));
        *self.hooks.lock().expect("the hooks") = Some(counter.clone());
        self.bump_epoch();
        self.editor
            .to_bytes(&self.packages)
            .map_err(|e| crate::CompileError::new(format!("can't write {}: {e}", self.name)))?;
        // `Ar << Class` for every export, as the tagging does.
        let core_class = self.editor.imports().iter().position(|import| {
            self.editor.names()[import.object_name]
                .name
                .eq_ignore_ascii_case("Class")
                && matches!(import.outer, ObjectRef::Import(p)
                    if self.editor.names()[self.editor.imports()[p].object_name]
                        .name
                        .eq_ignore_ascii_case("Core"))
        });
        for export in self.editor.exports() {
            match (export.class, core_class) {
                (ObjectRef::Null, Some(class)) => counter.object(ObjectRef::Import(class)),
                (class, _) => counter.object(class),
            };
        }
        let (exports, imports, names) = counter.counts();
        let created = self.creation_order();
        if std::env::var("USAGI_BUILD_TRACE").is_ok_and(|v| v == "counts") {
            let mut place = vec![0; created.len()];
            for (at, &i) in created.iter().enumerate() {
                place[i] = at;
            }
            for (i, count) in exports.iter().enumerate() {
                eprintln!(
                    "COUNT export {i} {count} {} {} {} @{}",
                    self.made[i].0,
                    self.made[i].1,
                    self.editor_path(ObjectRef::Export(i)),
                    place[i]
                );
            }
            for (i, count) in imports.iter().enumerate() {
                eprintln!(
                    "COUNT import {i} {count} {}",
                    self.editor_path(ObjectRef::Import(i))
                );
            }
            for (i, count) in names.iter().enumerate() {
                eprintln!("COUNT name {i} {count} {}", self.editor.names()[i].name);
            }
        }
        let sorted = |counts: &[u32], first: Vec<usize>| -> Vec<usize> {
            let mut order = first;
            crate::qsort::qsort(&mut order, |&a, &b| counts[b] as i32 - counts[a] as i32);
            order
        };
        // Names and imports start in the order of UCC's global tables; what
        // they don't have (or all of them, without) keeps its own order.
        let by_global = |len: usize, key: &dyn Fn(usize) -> Option<usize>| -> Vec<usize> {
            let mut order: Vec<usize> = (0..len).collect();
            if order.iter().any(|&i| key(i).is_some()) {
                order.sort_by_key(|&i| (key(i).unwrap_or(usize::MAX), i));
            }
            order
        };
        let name_list = by_global(names.len(), &|i| {
            self.global_names
                .get(&self.editor.names()[i].name.to_lowercase())
                .copied()
        });
        let import_list = by_global(imports.len(), &|i| {
            let class = &self.editor.names()[self.editor.imports()[i].class_name].name;
            let path = self.editor_path(ObjectRef::Import(i)).to_lowercase();
            self.global_objects
                .get(&format!("{path}|{}", class.to_lowercase()))
                .copied()
        });
        let reorder = Reorder::new(
            sorted(&names, name_list),
            sorted(&imports, import_list),
            sorted(&exports, created),
        );
        self.editor
            .reorder(&reorder)
            .map_err(|e| crate::CompileError::new(e.to_string()))?;
        *self.hooks.lock().expect("the hooks") = Some(Arc::new(Remap(reorder)));
        self.bump_epoch();
        self.synced = false;
        Ok(())
    }

    #[track_caller]
    fn env(&mut self) -> Result<Env> {
        if !self.synced && std::env::var("USAGI_BUILD_TRACE").is_ok() {
            eprintln!("SYNCAT {}", std::panic::Location::caller().line());
        }
        self.sync()?;
        Ok(
            Env::with_visible(Arc::clone(&self.packages), self.visible.clone())
                .with_cache(Arc::clone(&self.env_cache))
                .with_recency(Arc::clone(&self.global_objects))
                .with_target(self.target),
        )
    }

    /// Makes `packages` have the package as it is.
    fn sync(&mut self) -> Result<()> {
        if self.synced {
            return Ok(());
        }
        let t0 = std::time::Instant::now();
        // The package as it is, without writing it all again: only what
        // changed since the last time is made again.
        let mut package = self
            .editor
            .snapshot(&self.packages)
            .map_err(|e| crate::CompileError::new(format!("can't write {}: {e}", self.name)))?;
        package.name = self.name.clone();
        let size = package.size;
        let t1 = std::time::Instant::now();
        self.packages.add(package);
        self.synced = true;
        if std::env::var("USAGI_BUILD_TRACE").is_ok() {
            eprintln!(
                "sync: write {:?} read+add {:?} bytes {}",
                t1 - t0,
                t1.elapsed(),
                size
            );
        }
        Ok(())
    }

    /// An export: its record is serialized when the package is written,
    /// after what the object's tagged properties are.
    fn add<T: Serialize + Clone + Send + 'static>(
        &mut self,
        class: ObjectRef,
        outer: ObjectRef,
        name: &str,
        flags: u32,
        record: T,
        defaults: Option<DefaultSlot>,
    ) -> Result<(ObjectRef, Slot<T>)> {
        // A class's record starts its data: its defaults follow it, as
        // empty default properties. Everything else has its (empty) tagged properties first.
        let none = if class == ObjectRef::Null {
            None
        } else {
            Some(NameRef(self.editor.name("None") as i32))
        };
        let (version, licensee) = (
            self.editor.summary.version(),
            self.editor.summary.licensee_version(),
        );
        let slot = Slot::new(record);
        let kept = slot.clone();
        let hooks = Arc::clone(&self.hooks);
        let none_index = self.editor.name("None") as i32;
        // The data changes when the record does, or the defaults or hooks
        // (the epoch). None of these records has a lazy array, the only data
        // whose bytes depend on where they are.
        let probe = slot.clone();
        let epoch = Arc::clone(&self.epoch);
        let current = move || {
            let generation = probe.generation();
            let epoch = epoch.load(std::sync::atomic::Ordering::Relaxed);
            debug_assert!(generation < 1 << 40 && epoch < 1 << 24);
            epoch << 40 | generation
        };
        let object = self.editor.add_versioned(
            class,
            outer,
            name,
            ObjectFlags(flags),
            current,
            move |offset| {
                let hooks = hooks.lock().expect("the hooks").clone();
                let hooks_again = hooks.clone();
                let mut head = Saver::new(version, licensee).hooked(hooks.clone());
                if let Some(none) = none {
                    none.clone().serialize(&mut head)?;
                }
                let head = head.into_bytes();
                let mut saver = Saver::new(version, licensee)
                    .at(offset + head.len())
                    .hooked(hooks);
                kept.read(|r, _| r.clone().serialize(&mut saver))?;
                let mut data = head;
                data.extend(saver.into_bytes());
                if let Some(defaults) = &defaults {
                    let defaults = defaults.lock().expect("the defaults");
                    if defaults.tags.is_empty() {
                        let mut tail = Saver::new(version, licensee).hooked(hooks_again);
                        NameRef(none_index).serialize(&mut tail)?;
                        data.extend(tail.into_bytes());
                    } else {
                        data.extend(crate::defaults::serialize(&defaults, hooks_again.as_ref())?);
                    }
                }
                Ok(data)
            },
        );
        if let ObjectRef::Export(export) = object {
            slot.track(&self.changes, export);
        }
        self.made.push(self.context.clone());
        self.synced = false;
        let path = self.editor_path(object);
        self.paths.insert(path.to_lowercase(), object);
        Ok((object, slot))
    }

    fn editor_path(&self, object: ObjectRef) -> String {
        if let ObjectRef::Import(mut i) = object {
            let imports = self.editor.imports();
            let mut parts = Vec::new();
            loop {
                parts.push(self.editor.names()[imports[i].object_name].name.clone());
                match imports[i].outer {
                    ObjectRef::Import(outer) => i = outer,
                    _ => break,
                }
            }
            parts.reverse();
            return parts.join(".");
        }
        let ObjectRef::Export(i) = object else {
            return String::new();
        };
        let exports = self.editor.exports();
        let mut parts = Vec::new();
        let mut at = ObjectRef::Export(i);
        while let ObjectRef::Export(i) = at {
            let export = &exports[i];
            parts.push(self.editor.names()[export.object_name].name.to_string());
            at = export.outer;
        }
        parts.push(self.name.clone());
        parts.reverse();
        parts.join(".")
    }

    /// Adds a field with `Linked` and tracks how to set its next.
    fn add_field<T: Serialize + Linked + Clone + Send + 'static>(
        &mut self,
        class: ObjectRef,
        outer: ObjectRef,
        name: &str,
        flags: u32,
        record: T,
    ) -> Result<(Added, Slot<T>)> {
        let (object, slot) = self.add(class, outer, name, flags, record, None)?;
        let setter = slot.clone();
        let replicator = slot.clone();
        let added = Added {
            object,
            property: false,
            name: name.to_string(),
            function: false,
            set_next: Arc::new(move |next| setter.with(|r| r.field().next = next)),
            replicate: Arc::new(move |offset, reliable| {
                replicator.with(|r| r.replicate(offset, reliable))
            }),
        };
        Ok((added, slot))
    }

    /// The exports of a package with this lower case path.
    fn same_name(&mut self, package: &str, lower: &str) -> Result<Vec<usize>> {
        let key = package.to_lowercase();
        if !self.by_path.contains_key(&key) {
            let Some(loaded) = self.packages.get(package) else {
                bail!("There's no package '{package}'");
            };
            let mut map: HashMap<String, Vec<usize>> = HashMap::new();
            for i in 0..loaded.exports().len() {
                if let Some(path) = loaded.full_path(ObjectRef::Export(i)) {
                    map.entry(path.to_lowercase()).or_default().push(i);
                }
            }
            self.by_path.insert(key.clone(), map);
        }
        Ok(self.by_path[&key].get(lower).cloned().unwrap_or_default())
    }

    /// `object`, for an object of the class named.
    fn object_of(&mut self, class: &str, path: &str) -> Result<ObjectRef> {
        self.class_hint = Some(class.to_lowercase());
        let found = self.object(path);
        self.class_hint = None;
        found
    }

    /// The reference to the object at `path`: an export of this package, or
    /// an import of another's.
    fn object(&mut self, path: &str) -> Result<ObjectRef> {
        let lower = path.to_lowercase();
        if let Some(found) = self.paths.get(&lower) {
            return Ok(*found);
        }
        // A bare name, or a name in a group of a package, is found wherever
        // it is, as UCC finds it among the objects it has loaded.
        if let Some(full) = self.find_anywhere(&lower)? {
            if !full.eq_ignore_ascii_case(path) {
                return self.object(&full);
            }
        }
        let mut segments = path.split('.');
        let package = segments.next().unwrap_or(path);
        if package.eq_ignore_ascii_case(&self.name) {
            bail!("There's no object '{path}' in the package yet");
        }
        let index = self.index_of(package)?;
        let mut outer = self
            .editor
            .import("Core", "Package", ObjectRef::Null, package)
            .map_err(|e| crate::CompileError::new(e.to_string()))?;
        let mut so_far = package.to_string();
        for segment in segments {
            so_far = format!("{so_far}.{segment}");
            let mut found = index.by_path.get(&so_far.to_lowercase()).copied();
            if let Some(hint) = self.class_hint.clone() {
                // Objects of one name in a package: the one of that class.
                if found.is_some() && so_far.len() == path.len() {
                    let all = self.same_name(package, &so_far.to_lowercase())?;
                    let same = all
                        .iter()
                        .copied()
                        .find(|&i| class_of(&self.packages, package, i).1.to_lowercase() == hint);
                    found = same.or(found);
                }
            }
            let (class_package, class_name) = match found {
                Some(export) => class_of(&self.packages, package, export),
                None => ("Core".to_string(), "Class".to_string()),
            };
            outer = self
                .editor
                .import(&class_package, &class_name, outer, segment)
                .map_err(|e| crate::CompileError::new(e.to_string()))?;
        }
        Ok(outer)
    }

    /// The full path of the object a bare name or a `Package.Name` stands
    /// for, when it isn't an object by that exact path.
    fn find_anywhere(&mut self, lower: &str) -> Result<Option<String>> {
        if let Some(found) = self.found_anywhere.get(lower) {
            return Ok(found.clone());
        }
        let found = self.find_anywhere_uncached(lower)?;
        // This package's objects change as it's built.
        if !lower
            .split_once('.')
            .is_some_and(|(package, _)| package.eq_ignore_ascii_case(&self.name))
        {
            self.found_anywhere.insert(lower.to_string(), found.clone());
        }
        Ok(found)
    }

    fn find_anywhere_uncached(&mut self, lower: &str) -> Result<Option<String>> {
        let (package, name) = match lower.split_once('.') {
            None => (None, lower),
            Some((package, name)) if !name.contains('.') => (Some(package), name),
            _ => return Ok(None),
        };
        let suffix = format!(".{name}");
        let mut packages: Vec<String> = match package {
            Some(package) => vec![package.to_string()],
            None => {
                let mut all: Vec<String> = self.visible.iter().map(|p| p.to_lowercase()).collect();
                for package in &self.obj_loaded {
                    let package = package.to_lowercase();
                    if !all.contains(&package) {
                        all.push(package);
                    }
                }
                all
            }
        };
        packages.reverse();
        for package in packages {
            if self.packages.get(&package).is_none() {
                continue;
            }
            let index = self.index_of(&package)?;
            let by_name = self.by_name_of(&package)?;
            let prefix = format!("{package}.");
            // Only objects of the package itself or of its groups, not a
            // class's members.
            let mut keys: Vec<&String> = Vec::new();
            for key in by_name.get(name).into_iter().flatten() {
                if !key.starts_with(&prefix) {
                    continue;
                }
                let parent = &key[..key.len() - suffix.len()];
                let in_group = match index.by_path.get(parent) {
                    None => true,
                    Some(&export) => class_of(&self.packages, &package, export).1 == "Package",
                };
                // A group isn't what a name refers to when a group has an
                // object of that name (`Pkg.Skin` is `Pkg.Skin.Skin`).
                let is_group = index
                    .by_path
                    .get(key.as_str())
                    .is_some_and(|&e| class_of(&self.packages, &package, e).1 == "Package");
                if in_group && !is_group {
                    keys.push(key);
                }
            }
            keys.sort();
            // The object itself, before any in a group.
            // Of those at the same depth, the one made last: a hash chain
            // lists it first.
            let depth = |k: &String| k.matches('.').count();
            let shallowest = keys.iter().map(|k| depth(k)).min().unwrap_or(0);
            let made = |key: &String| -> Option<usize> {
                let class = class_of(&self.packages, &package, index.by_path[key.as_str()]).1;
                self.global_objects
                    .get(&format!("{key}|{}", class.to_lowercase()))
                    .copied()
            };
            if let Some(found) = keys
                .iter()
                .filter(|k| depth(k) == shallowest)
                .max_by_key(|k| (made(k), std::cmp::Reverse(k.as_str())))
            {
                if package_exact(lower, found) {
                    return Ok(None);
                }
                let export = index.by_path[*found];
                let loaded = self.packages.get(&package);
                return Ok(loaded
                    .and_then(|l| l.full_path(ObjectRef::Export(export)))
                    .or_else(|| Some((*found).clone())));
            }
        }
        Ok(None)
    }

    /// The paths of [`index_of`](Self::index_of), by their last name.
    fn by_name_of(&mut self, package: &str) -> Result<Arc<HashMap<String, Vec<String>>>> {
        let key = package.to_lowercase();
        if let Some(found) = self.others_by_name.get(&key) {
            return Ok(Arc::clone(found));
        }
        let index = self.index_of(package)?;
        let mut map: HashMap<String, Vec<String>> = HashMap::new();
        for path in index.by_path.keys() {
            let name = path.rsplit('.').next().unwrap_or(path);
            map.entry(name.to_string()).or_default().push(path.clone());
        }
        let map = Arc::new(map);
        self.others_by_name.insert(key, Arc::clone(&map));
        Ok(map)
    }

    /// The objects of a package of the game, by path and by name.
    fn index_of(&mut self, package: &str) -> Result<Arc<usagi_pkg::ExportIndex>> {
        let key = package.to_lowercase();
        if let Some(found) = self.others.get(&key) {
            return Ok(Arc::clone(found));
        }
        let Some(index) = self.packages.export_index(package) else {
            bail!("There's no package '{package}'");
        };
        // Kept as it was first found, as the package doesn't change.
        self.others.insert(key, Arc::clone(&index));
        Ok(index)
    }

    /// A name's reference.
    fn name_ref(&mut self, name: &str) -> NameRef {
        NameRef(self.editor.name(name) as i32)
    }

    fn core(&mut self, name: &str) -> Result<ObjectRef> {
        self.object(&format!("Core.{name}"))
    }

    /// The class named `name`, in this package or those it can see.
    fn find_class(&self, name: &str) -> Option<Scope> {
        if name.contains('.') {
            return self.packages.class_scope(name);
        }
        let mut found = self.packages.class_scope(&format!("{}.{name}", self.name));
        for package in &self.visible {
            if let Some(scope) = self.packages.class_scope(&format!("{package}.{name}")) {
                found = Some(scope);
            }
        }
        found
    }

    /// A class's objects.
    /// The package names that class `scope`, of another package, and its
    /// superclasses give a stub's package imports, in order.
    fn chain(&mut self, scope: &Scope) -> Arc<Vec<String>> {
        let key = (Arc::as_ptr(&scope.package) as usize, scope.export);
        if let Some((_, names)) = self.chains.get(&key) {
            return Arc::clone(names);
        }
        let mut names = class_imports(scope);
        if let Some(Some(parent)) = self.packages.superclass(scope) {
            names.extend(self.chain(&parent).iter().cloned());
        }
        let names = Arc::new(names);
        self.chains
            .insert(key, (Arc::clone(&scope.package), Arc::clone(&names)));
        names
    }

    fn stub(&mut self, source: &Source) -> Result<(ObjectRef, Slot<Class>)> {
        self.sync()?;
        self.context = (0, class_name_of(source).unwrap_or_default().to_lowercase());
        let declaration = source
            .program
            .statements
            .iter()
            .find_map(|s| match &s.data {
                ProgramStatement::ClassDeclaration(c) => Some(c),
                _ => None,
            });
        let Some(declaration) = declaration else {
            bail!("There's no class declaration");
        };
        let class_name = declaration.data.name.string.clone();
        let parent = declaration
            .data
            .parent_class
            .as_ref()
            .map(|p| p.string.clone());
        let parent_scope = match &parent {
            Some(p) => match self.find_class(p) {
                Some(scope) => Some(scope),
                None => bail!("Class '{p}' not found"),
            },
            None => None,
        };
        // The class, with only what its place in the hierarchy says, so
        // that what's looked up from it can be.
        let super_ref = match &parent_scope {
            Some(scope) => {
                let path = format!(
                    "{}.{}",
                    scope.package.name,
                    parent.clone().unwrap_or_default()
                );
                let object_path = {
                    let export = &scope.package.exports()[scope.export];
                    format!(
                        "{}.{}",
                        scope.package.name,
                        scope.package.name(export.object_name)
                    )
                };
                let _ = path;
                self.object(&object_path)?
            }
            None => ObjectRef::Null,
        };
        let imports = {
            let mut names = vec![self.name.clone()];
            let mut current = parent_scope.clone();
            while let Some(scope) = current {
                // Another package's classes don't change while this one is
                // built.
                if !scope.package.name.eq_ignore_ascii_case(&self.name) {
                    names.extend(self.chain(&scope).iter().cloned());
                    break;
                }
                names.extend(class_imports(&scope));
                current = self.packages.superclass(&scope).flatten();
            }
            let mut seen: Vec<String> = Vec::new();
            for n in names {
                if !seen.iter().any(|s| s.eq_ignore_ascii_case(&n)) {
                    seen.push(n);
                }
            }
            seen
        };
        let package_imports: Vec<NameRef> = imports.iter().map(|n| self.name_ref(n)).collect();
        let friendly = self.name_ref(&class_name);
        let slot = DefaultSlot::default();
        self.default_slots
            .insert(class_name.to_lowercase(), Arc::clone(&slot));
        let (object, record) = self.add(
            ObjectRef::Null,
            ObjectRef::Null,
            &class_name,
            CLASS_OBJECT_FLAGS,
            Class {
                state: State {
                    structure: Struct {
                        field: PkgField {
                            super_field: super_ref,
                            next: ObjectRef::Null,
                        },
                        friendly_name: friendly,
                        struct_flags: Some(0),
                        line: -1,
                        text_pos: -1,
                        ..Struct::default()
                    },
                    ignore_mask: u64::MAX,
                    label_table_offset: 0xFFFF,
                    ..State::default()
                },
                package_imports,
                within: Some(ObjectRef::Null),
                config_name: Some(NameRef(0)),
                hide_categories: Some(Vec::new()),
                ..Class::default()
            },
            Some(slot),
        )?;
        self.editor
            .set_super_struct(object, super_ref)
            .map_err(|e| crate::CompileError::new(e.to_string()))?;
        self.classes.insert(class_name.to_lowercase());
        // Its text.
        let imported = self.class_text(source);
        let text_class = self.core("TextBuffer")?;
        let (text_object, _) = self.add(
            text_class,
            object,
            "ScriptText",
            TEXT_OBJECT_FLAGS,
            TextBuffer {
                pos: 0,
                top: 0,
                text: fstring(&imported.script_text),
            },
            None,
        )?;
        record.with(|c| c.state.structure.script_text = text_object);

        Ok((object, record))
    }

    /// The fields a class declares, in the order UCC links them: what's
    /// declared in the class backwards (each new one goes first), then
    /// the variables in order.
    fn declarations(
        &mut self,
        source: &'a Source,
        object: ObjectRef,
        record: &Slot<Class>,
    ) -> Result<()> {
        let class_name = class_name_of(source).unwrap_or_default();
        self.report(&format!("Parsing {class_name}"));
        let saved = std::mem::replace(&mut self.context, (1, class_name.to_lowercase()));
        let result = self
            .declarations_in(source, object, record)
            .map_err(source.locate_in_class());
        self.context = saved;
        result
    }

    fn declarations_in(
        &mut self,
        source: &'a Source,
        object: ObjectRef,
        record: &Slot<Class>,
    ) -> Result<()> {
        let program = &source.program;
        // The class it extends is complete before it is.
        if let Some(parent) = parent_name(source) {
            if let Some((parent_source, parent_object, parent_record)) =
                self.todo.remove(&parent.to_lowercase())
            {
                self.declarations(parent_source, parent_object, &parent_record)?;
            }
        }
        // Its `#exec` lines run as UCC's first pass meets them, before what
        // it declares can name what they make.
        self.run_execs(source)?;
        let class_path = self.editor_path(object);
        let class_name = class_path.rsplit('.').next().unwrap_or("").to_string();
        // The class's fields, first first: a new field goes to the front,
        // a variable after the last one there is.
        let mut fields: Vec<Added> = Vec::new();
        let mut items: Vec<Item<'a>> = Vec::new();
        // The flags and types of the class's variables, for its own flags.
        let mut held: Vec<(u32, Option<VarType>)> = Vec::new();
        for statement in &program.statements {
            // Each declaration's error is at its line.
            let mut declare = || -> Result<()> {
                match &statement.data {
                    ProgramStatement::ConstDeclaration(c) => {
                        self.types_dirty = true;
                        let header = const_header(&source.text, &c.data)?;
                        let class_ref = self.core("Const")?;
                        let (added, _) = self.add_field(
                            class_ref,
                            object,
                            &header.name,
                            OBJECT_FLAGS & !RF_PUBLIC,
                            Const {
                                field: PkgField::default(),
                                value: fstring(&header.value),
                            },
                        )?;
                        fields.insert(0, added);
                    }
                    ProgramStatement::EnumDeclaration(e) => {
                        let added = self.declare_enum(object, &e.data)?;
                        self.types_dirty = true;
                        fields.insert(0, added);
                    }
                    ProgramStatement::StructDeclaration(s) => {
                        let added = self.declare_struct(program, object, &s.data)?;
                        self.types_dirty = true;
                        fields.insert(0, added);
                    }
                    ProgramStatement::FunctionDeclaration(f) => {
                        let (added, delegate, slot, children, overridden) =
                            self.declare_function(source, &class_path, object, None, &f.data)?;
                        fields.insert(0, added.clone());
                        items.insert(
                            0,
                            Item::Function(FnWork {
                                added,
                                slot,
                                declaration: &f.data,
                                children,
                                overridden,
                            }),
                        );
                        if let Some(delegate) = delegate {
                            let at = fields.iter().rposition(|a| a.property).map_or(0, |i| i + 1);
                            fields.insert(at, delegate);
                        }
                    }
                    ProgramStatement::StateDeclaration(st) => {
                        let work = self.declare_state(
                            source,
                            &class_path,
                            object,
                            st,
                            statement.span.end,
                            &mut fields,
                            record,
                        )?;
                        items.insert(0, Item::State(work));
                    }
                    ProgramStatement::VarDeclaration(v) => {
                        // A type a variable declares is made first, and is the
                        // class's like any other.
                        let mut ty = &v.data.type_;
                        if let Type::Array(inner) = ty {
                            ty = inner;
                        }
                        match ty {
                            Type::Enum(e) => {
                                let added = self.declare_enum(object, &e.data)?;
                                self.types_dirty = true;
                                fields.insert(0, added);
                            }
                            Type::Struct(st) => {
                                let added = self.declare_struct(program, object, &st.data)?;
                                self.types_dirty = true;
                                fields.insert(0, added);
                            }
                            _ => {}
                        }
                        let env = self.env_if(self.types_dirty)?;
                        let class = env.class(&class_path)?;
                        let headers = variable_headers(
                            &class_name,
                            &v.data,
                            |n| const_value(program, &env, &class, n),
                            |n| array_count_value(program, &env, &class, n),
                            // Auto-instanced classes' flags are added at the end
                            // (`auto_instance_properties`), as saving does.
                            |_| false,
                        )?;
                        let types = crate::declare::variable_types(&env, &class, &v.data);
                        for ((h, name), t) in headers.iter().zip(&v.data.names).zip(types) {
                            let (added, flags) = self.property(
                                &env,
                                &class,
                                object,
                                h,
                                &v.data.type_,
                                name.data.size.is_some(),
                            )?;
                            held.push((flags, t.ok()));
                            let at = fields.iter().rposition(|a| a.property).map_or(0, |i| i + 1);
                            fields.insert(at, added);
                        }
                    }
                    _ => {}
                }
                Ok(())
            };
            declare().map_err(source.locate(source.line(statement.span.start)))?;
            relink(&fields, record);
            self.synced = false;
        }
        self.finish_class(source, object, record, &held)?;
        self.work.push(ClassWork {
            source,
            object,
            record: record.clone(),
            fields,
            items,
        });
        Ok(())
    }

    fn declare_enum(
        &mut self,
        object: ObjectRef,
        e: &usagi_core::ast::EnumDeclaration,
    ) -> Result<Added> {
        let tags = enum_tags(e)?;
        let names: Vec<NameRef> = tags.iter().map(|t| self.name_ref(t)).collect();
        let class_ref = self.core("Enum")?;
        let (added, _) = self.add_field(
            class_ref,
            object,
            &e.name.string,
            OBJECT_FLAGS,
            Enum {
                field: PkgField::default(),
                names,
            },
        )?;
        Ok(added)
    }

    fn declare_struct(
        &mut self,
        program: &Program,
        object: ObjectRef,
        s: &usagi_core::ast::StructDeclaration,
    ) -> Result<Added> {
        let class_path = self.editor_path(object);

        let env = self.env()?;
        let class = env.class(&class_path)?;
        let parent = struct_parent(&env, &class, s)?;
        let parent_flags = match &parent {
            Some(p) => env.read::<Struct>(p)?.0.struct_flags.unwrap_or(0),
            None => 0,
        };
        let header = struct_header(
            s,
            parent_flags,
            |n| const_value(program, &env, &class, n),
            |n| array_count_value(program, &env, &class, n),
            // Auto-instanced classes' flags are added at the end
            // (`auto_instance_properties`), as saving does.
            |_| false,
        )?;
        let class_ref = self.core("Struct")?;
        let friendly = self.name_ref(&header.name);
        let (added, slot) = self.add_field(
            class_ref,
            object,
            &header.name,
            OBJECT_FLAGS,
            Struct {
                friendly_name: friendly,
                struct_flags: Some(header.flags),
                ..Struct::default()
            },
        )?;
        if let Some(parent) = &parent {
            let parent_ref = self.object(&env.path(parent))?;
            self.editor
                .set_super_struct(added.object, parent_ref)
                .map_err(|e| crate::CompileError::new(e.to_string()))?;
            slot.with(|s| s.field.super_field = parent_ref);
        }
        let mut members = Vec::new();
        let mut declared = s.members.iter().flat_map(|m| {
            m.data
                .names
                .iter()
                .map(move |n| (&m.data.type_, n.data.size.is_some()))
        });
        for header in &header.members {
            let Some((ty, sized)) = declared.next() else {
                bail!("A member has no declaration");
            };
            // The struct is in the package the properties are
            // looked up from.
            let env = self.env()?;
            let class = env.class(&class_path)?;
            members.push(
                self.property(&env, &class, added.object, header, ty, sized)?
                    .0,
            );
        }
        chain(&members);
        if let Some(first) = members.first() {
            slot.with(|s| s.children = first.object);
        }
        Ok(added)
    }

    /// A function: its object, its parameters and what it overrides. A
    /// delegate also has the property that holds it, which comes back.
    fn declare_function(
        &mut self,
        source: &Source,
        class_path: &str,
        outer: ObjectRef,
        state: Option<&Scope>,
        declaration: &usagi_core::ast::FunctionDeclaration,
    ) -> Result<(
        Added,
        Option<Added>,
        Slot<usagi_pkg::Function>,
        Vec<Added>,
        Option<Arc<usagi_pkg::FunctionDecl>>,
    )> {
        let env = self.env_if(self.types_dirty || state.is_some())?;
        let class = env.class(class_path)?;
        let inherited = crate::declare::inherited_flags(
            &env,
            &class,
            state.map(|s| env.name(s)).as_deref(),
            &declaration.name.string,
        )
        .unwrap_or(0);
        let header = function_header(declaration, inherited)?;
        // What it overrides: in a state, the same function of the state it
        // extends, else the class's; in a class, the superclass's.
        let overridden = {
            let packages = &env.packages;
            let named = |f: &usagi_pkg::FunctionDecl| f.name.eq_ignore_ascii_case(&header.name);
            let found = match state {
                Some(state) => env
                    .superclass(state)
                    .and_then(|parent| packages.find_in_state_chain(&parent, &header.friendly_name))
                    .filter(|f| named(f))
                    .or_else(|| {
                        packages
                            .find_functions(&class, &header.friendly_name)
                            .and_then(|all| all.into_iter().find(|f| named(f)))
                    }),
                None => env.superclass(&class).and_then(|parent| {
                    packages
                        .find_functions(&parent, &header.friendly_name)
                        .and_then(|all| all.into_iter().find(|f| named(f)))
                }),
            };
            found.filter(|f| f.flags & FUNC_PRIVATE == 0)
        };
        let super_ref = match &overridden {
            Some(f) => self.object(&env.path(&f.scope))?,
            None => ObjectRef::Null,
        };
        let net = crate::declare::net_flags(inherited, None);
        let friendly = self.name_ref(&header.friendly_name);
        let function_class = self.core("Function")?;
        // UCC notes where the code starts in its first pass: at the first
        // token that isn't a declaration (or the `}` if there is none).
        let positions = self.positions(source);
        let (position_line, position_at) = match &declaration.body {
            Some(body) => {
                let first = body.statements.iter().find_map(|s| match s {
                    usagi_core::ast::FunctionBodyStatement::CodeStatement(c) => Some(c.span.start),
                    _ => None,
                });
                let at = first.unwrap_or_else(|| body.span.end.saturating_sub(1));
                positions.token(at)
            }
            None => positions.code(declaration_end(&source.text, declaration.name.span.end)),
        };
        let (mut added, slot) = self.add_field(
            function_class,
            outer,
            &header.name,
            OBJECT_FLAGS,
            usagi_pkg::Function {
                structure: Struct {
                    field: PkgField {
                        super_field: super_ref,
                        next: ObjectRef::Null,
                    },
                    friendly_name: friendly,
                    struct_flags: Some(0),
                    line: position_line,
                    text_pos: position_at,
                    ..Struct::default()
                },
                native: header.native,
                operator_precedence: header.operator_precedence,
                flags: header.flags | net,
                ..usagi_pkg::Function::default()
            },
        )?;
        added.function = true;
        self.editor
            .set_super_struct(added.object, super_ref)
            .map_err(|e| crate::CompileError::new(e.to_string()))?;
        // Its parameters, then its return value.
        let mut children: Vec<Added> = Vec::new();
        let env = self.env_stale();
        let class = env.class(class_path)?;
        let mut types: Vec<(&Type, bool, i32)> = Vec::new();
        for a in &declaration.arguments {
            let mut constant = |n: &str| const_value(&source.program, &env, &class, n);
            let mut array_count = |n: &str| array_count_value(&source.program, &env, &class, n);
            let dim = crate::declare::names_to_headers(
                std::slice::from_ref(&a.data.name),
                0,
                None,
                false,
                false,
                &mut constant,
                &mut array_count,
            )?[0]
                .array_dim;
            types.push((&a.data.type_, a.data.name.data.size.is_some(), dim));
        }
        if let Some(ty) = &declaration.return_type {
            types.push((ty, false, 1));
        }
        for (parameter, (ty, sized, array_dim)) in header.parameters.iter().zip(types) {
            let vh = VariableHeader {
                name: parameter.name.clone(),
                array_dim,
                flags: parameter.flags,
                category: None,
                private: false,
                protected: false,
            };
            let (param, _) = self.property(&env, &class, added.object, &vh, ty, sized)?;
            children.push(param);
        }
        chain(&children);
        if let Some(first) = children.first() {
            slot.with(|f| f.structure.children = first.object);
        }
        // A delegate's property.
        let delegate = if header.flags & FUNC_DELEGATE != 0 {
            self.types_dirty = true;
            let vh = crate::declare::delegate_variable(&header.friendly_name);
            let delegate_class = self.core("DelegateProperty")?;
            let category = self.name_ref("None");
            let (mut property, _) = self.add_field(
                delegate_class,
                outer,
                &vh.name,
                OBJECT_FLAGS,
                PropertyDecl {
                    array_dim: 1,
                    flags: vh.flags | CPF_NEED_CTOR_LINK,
                    category,
                    kind: PropertyKind::Delegate {
                        function: added.object,
                    },
                    ..PropertyDecl::default()
                },
            )?;
            property.property = true;
            Some(property)
        } else {
            None
        };
        Ok((added, delegate, slot, children, overridden))
    }

    /// A state: its object and the functions it declares.
    fn declare_state(
        &mut self,
        source: &'a Source,
        class_path: &str,
        outer: ObjectRef,
        declaration: &'a usagi_core::ast::StateDeclaration,
        end: usize,
        class_fields: &mut Vec<Added>,
        class_record: &Slot<Class>,
    ) -> Result<StateWork<'a>> {
        let env = self.env()?;
        let class = env.class(class_path)?;
        // The state it extends, or the one it overrides.
        let parent = match &declaration.parent {
            Some(p) => env.packages.find_state(&class, &p.string),
            None => env
                .superclass(&class)
                .and_then(|c| env.packages.find_state(&c, &declaration.name.string)),
        };
        let inherited = match &parent {
            Some(p) => env.read::<State>(p).map(|(s, _)| s.probe_mask).unwrap_or(0),
            None => 0,
        };
        let header = crate::declare::state_header(declaration, inherited);
        let parent_ref = match &parent {
            Some(p) => self.object(&env.path(p))?,
            None => ObjectRef::Null,
        };
        // Where its code starts: at its first label, or past the `}` and
        // its line end.
        let positions = self.positions(source);
        let (state_line, state_pos) = match declaration.labels.first() {
            Some(label) => positions.token(skip_space(&source.text, label.label.span.start)),
            None => {
                let (line, at) = positions.code(end);
                (line, at - 1)
            }
        };
        let state_class = self.core("State")?;
        let friendly = self.name_ref(&declaration.name.string);
        let (added, slot) = self.add_field(
            state_class,
            outer,
            &declaration.name.string,
            OBJECT_FLAGS,
            State {
                structure: Struct {
                    field: PkgField {
                        super_field: parent_ref,
                        next: ObjectRef::Null,
                    },
                    friendly_name: friendly,
                    struct_flags: Some(0),
                    line: state_line,
                    text_pos: state_pos,
                    ..Struct::default()
                },
                probe_mask: header.probe_mask,
                ignore_mask: header.ignore_mask,
                label_table_offset: 0xFFFF,
                state_flags: header.flags,
            },
        )?;
        self.editor
            .set_super_struct(added.object, parent_ref)
            .map_err(|e| crate::CompileError::new(e.to_string()))?;
        class_fields.insert(0, added.clone());
        relink(class_fields, class_record);
        self.synced = false;
        let env = self.env()?;
        let class = env.class(class_path)?;
        let Some(state_scope) = env.packages.find_state(&class, &declaration.name.string) else {
            bail!("state '{}' isn't in the package", declaration.name.string);
        };
        let mut functions: Vec<Added> = Vec::new();
        let mut works: Vec<FnWork<'a>> = Vec::new();
        // `ignores`: a function that does nothing, for each ignored function
        // that isn't a probe, made as the state's first statement.
        let mut stubs = Vec::new();
        for ignored in &declaration.ignores {
            if crate::declare::probe_bit(&ignored.string).is_none() {
                let (stub, stub_slot, original) = self.ignored_function(
                    source,
                    class_path,
                    added.object,
                    ignored.span.end,
                    &ignored.string,
                )?;
                stubs.push((stub_slot, original));
                functions.insert(0, stub);
                chain(&functions);
                if let Some(first) = functions.first() {
                    slot.with(|s| s.structure.children = first.object);
                }
            }
        }
        for statement in &declaration.statements {
            match statement {
                usagi_core::ast::StateStatement::FunctionDeclaration(f) => {
                    let (function, _, function_slot, children, overridden) = self
                        .declare_function(
                            source,
                            class_path,
                            added.object,
                            Some(&state_scope),
                            &f.data,
                        )?;
                    functions.insert(0, function.clone());
                    works.insert(
                        0,
                        FnWork {
                            added: function,
                            slot: function_slot,
                            declaration: &f.data,
                            children,
                            overridden,
                        },
                    );
                    chain(&functions);
                    if let Some(first) = functions.first() {
                        slot.with(|s| s.structure.children = first.object);
                    }
                }
                usagi_core::ast::StateStatement::ConstDeclaration(c) => {
                    let header = const_header(&source.text, &c.data)?;
                    let class_ref = self.core("Const")?;
                    let (constant, _) = self.add_field(
                        class_ref,
                        class_object_of(&self.paths, class_path),
                        &header.name,
                        OBJECT_FLAGS & !RF_PUBLIC,
                        Const {
                            field: PkgField::default(),
                            value: fstring(&header.value),
                        },
                    )?;
                    class_fields.insert(0, constant);
                    relink(class_fields, class_record);
                    self.synced = false;
                }
            }
        }
        chain(&functions);
        if let Some(first) = functions.first() {
            slot.with(|s| s.structure.children = first.object);
        }
        relink(class_fields, class_record);
        self.synced = false;
        Ok(StateWork {
            slot,
            object: added.object,
            stubs,
            declaration,
            functions: works,
        })
    }

    /// The function `ignores` makes in a state to intercept a call to the
    /// class's function `name` (`CompileDeclaration`, `NAME_Ignores`): the
    /// same parameters, no code, and the same `FUNC_FuncOverrideMatch`
    /// flags. `end` is where its name ends in the source.
    fn ignored_function(
        &mut self,
        source: &Source,
        class_path: &str,
        outer: ObjectRef,
        end: usize,
        name: &str,
    ) -> Result<(
        Added,
        Slot<usagi_pkg::Function>,
        Arc<usagi_pkg::FunctionDecl>,
    )> {
        use crate::declare::{
            FUNC_EXEC, FUNC_FINAL, FUNC_ITERATOR, FUNC_LATENT, FUNC_PRE_OPERATOR, FUNC_PROTECTED,
            FUNC_PUBLIC, FUNC_STATIC,
        };
        const OVERRIDE_MATCH: u32 = FUNC_EXEC
            | FUNC_FINAL
            | FUNC_LATENT
            | FUNC_PRE_OPERATOR
            | FUNC_ITERATOR
            | FUNC_STATIC
            | FUNC_PUBLIC
            | FUNC_PROTECTED;
        let env = self.env()?;
        let class = env.class(class_path)?;
        let Some(original) = env
            .packages
            .find_functions(&class, name)
            .and_then(|all| all.into_iter().next())
        else {
            bail!("'Ignores': '{name}' is not a function");
        };
        if original.flags & FUNC_FINAL != 0 {
            bail!("'{name}': Cannot ignore final functions");
        }
        let super_ref = self.object(&env.path(&original.scope))?;
        let friendly = self.name_ref(&original.friendly_name);
        let function_class = self.core("Function")?;
        let positions = self.positions(source);
        let (line, text_pos) = positions.code(end);
        let (mut added, slot) = self.add_field(
            function_class,
            outer,
            &original.name,
            OBJECT_FLAGS,
            usagi_pkg::Function {
                structure: Struct {
                    field: PkgField {
                        super_field: super_ref,
                        next: ObjectRef::Null,
                    },
                    friendly_name: friendly,
                    struct_flags: Some(0),
                    line,
                    text_pos,
                    script: usagi_pkg::script::Script {
                        size: 0,
                        exprs: vec![Expr::Return(Box::new(Expr::Nothing)), Expr::EndOfScript],
                    },
                    ..Struct::default()
                },
                flags: original.flags & OVERRIDE_MATCH,
                ..usagi_pkg::Function::default()
            },
        )?;
        added.function = true;
        self.editor
            .set_super_struct(added.object, super_ref)
            .map_err(|e| crate::CompileError::new(e.to_string()))?;
        // The parameters, copied.
        let mut children: Vec<Added> = Vec::new();
        for parameter in &original.parameters {
            if parameter.flags & crate::types::CPF_PARM == 0 {
                break;
            }
            let (class_name, kind) = self.copied_kind(&env, &parameter.ty)?;
            let class_ref = self.core(class_name)?;
            let category = self.name_ref("None");
            let object_class = match &kind {
                PropertyKind::Object { class } => Some(*class),
                _ => None,
            };
            let (mut property, property_slot) = self.add_field(
                class_ref,
                added.object,
                &parameter.name,
                OBJECT_FLAGS,
                PropertyDecl {
                    array_dim: parameter.array_dim,
                    flags: parameter.flags,
                    category,
                    kind,
                    ..PropertyDecl::default()
                },
            )?;
            if let Some(class) = object_class {
                self.object_props.push((property_slot, class));
            }
            property.property = true;
            children.push(property);
        }
        chain(&children);
        if let Some(first) = children.first() {
            slot.with(|f| f.structure.children = first.object);
        }
        self.types_dirty = true;
        self.synced = false;
        Ok((added, slot, original))
    }

    /// The class and kind of a property made like one that's read.
    fn copied_kind(
        &mut self,
        env: &Env,
        ty: &usagi_pkg::Type,
    ) -> Result<(&'static str, PropertyKind)> {
        use usagi_pkg::{StructRef, Type as T};
        Ok(match ty {
            T::Byte(enumeration) => {
                let enumeration = match enumeration {
                    Some(scope) => self.object(&env.path(scope))?,
                    None => ObjectRef::Null,
                };
                ("ByteProperty", PropertyKind::Byte { enumeration })
            }
            T::Int => ("IntProperty", PropertyKind::Int),
            T::Bool => ("BoolProperty", PropertyKind::Bool),
            T::Float => ("FloatProperty", PropertyKind::Float),
            T::Name => ("NameProperty", PropertyKind::Name),
            T::Str => ("StrProperty", PropertyKind::Str),
            T::Pointer => ("PointerProperty", PropertyKind::Pointer),
            T::FixedArray(inner, _) => return self.copied_kind(env, inner),
            T::Object {
                class,
                meta_class: Some(meta),
            } => {
                let _ = class;
                let class = self.core("Class")?;
                let meta_class = self.object(meta)?;
                ("ClassProperty", PropertyKind::Class { class, meta_class })
            }
            T::Object {
                class: Some(class),
                meta_class: None,
            } => {
                let class = self.object(class)?;
                ("ObjectProperty", PropertyKind::Object { class })
            }
            T::Struct(_, Some(StructRef::Script(scope))) => {
                let structure = self.object(&env.path(scope))?;
                ("StructProperty", PropertyKind::Struct { structure })
            }
            _ => bail!("Unknown property type"),
        })
    }

    /// The second pass over a class: its replication, then its functions and
    /// states, each compiled, and the dependencies they leave.
    fn second_pass(&mut self, work: &mut ClassWork<'a>) -> Result<()> {
        let source = work.source;
        let program = &source.program;
        let class_path = self.editor_path(work.object);
        let env = self.env()?;
        let class = env.class(&class_path)?;
        // The class itself, and the class it extends.
        let mut depends: Vec<String> = vec![class_path.clone()];
        if let Some(parent) = env.superclass(&class) {
            depends.push(env.path(&parent));
        }
        for statement in &program.statements {
            let ProgramStatement::ReplicationBlock(block) = &statement.data else {
                continue;
            };
            let mut linker = BuildLinker::new(self);
            let result =
                crate::compile::compile_replication(&env, &mut linker, &class, block, &source.text);
            let (found, failure) = linker.finish();
            let replication = result.map_err(source.locate(source.line(statement.span.start)))?;
            if let Some(failure) = failure {
                return Err(failure);
            }
            depends.extend(found);
            let position =
                crate::import::replication_position(&self.class_text(source).script_text);
            work.record.with(|c| {
                c.state.structure.script = usagi_pkg::script::Script {
                    size: 0,
                    exprs: replication.script.clone(),
                };
                if let Some((line, at)) = position {
                    c.state.structure.line = line;
                    c.state.structure.text_pos = at;
                }
            });
            for member in &replication.members {
                if let Some(field) = work.fields.iter().find(|f| {
                    f.name.eq_ignore_ascii_case(&member.name)
                        && f.function == member.function
                        && (f.property || f.function)
                }) {
                    (field.replicate)(member.offset, member.reliable);
                    self.net_dirty = true;
                    if let ObjectRef::Export(e) = field.object {
                        self.replicated.insert(e);
                    }
                }
            }
        }
        // Every function's locals first, so that one write of the package
        // serves the whole class.
        // In the order the second pass visits them: the class's children
        // (`items` has the last declared first), and a function takes its
        // super's flags as they are then.
        for item in &mut work.items {
            match item {
                Item::Function(function) => self.inherit_net(function)?,
                Item::State(state) => {
                    for function in &mut state.functions {
                        self.inherit_net(function)?;
                    }
                    for (slot, original) in state.stubs.iter().rev() {
                        self.inherit_net_from(slot, original)?;
                    }
                }
            }
        }
        let env = self.env()?;
        let class = env.class(&class_path)?;
        for item in &mut work.items {
            match item {
                Item::Function(function) => {
                    let anchor = function.added.object;
                    self.add_locals(
                        source,
                        &env,
                        &class,
                        (work.object, &mut work.fields, &work.record),
                        function,
                        anchor,
                    )?
                }
                Item::State(state) => {
                    let anchor = state.object;
                    for function in &mut state.functions {
                        self.add_locals(
                            source,
                            &env,
                            &class,
                            (work.object, &mut work.fields, &work.record),
                            function,
                            anchor,
                        )?;
                    }
                }
            }
        }
        self.synced = false;
        for item in &mut work.items {
            match item {
                Item::Function(function) => {
                    let at = source.line(function.declaration.name.span.start);
                    let found = self
                        .compile_function_item(source, &class_path, None, function)
                        .map_err(source.locate(at))?;
                    depends.extend(found);
                }
                Item::State(state) => {
                    let state_name = state.declaration.name.string.clone();
                    for function in &mut state.functions {
                        let at = source.line(function.declaration.name.span.start);
                        let found = self
                            .compile_function_item(source, &class_path, Some(&state_name), function)
                            .map_err(source.locate(at))?;
                        depends.extend(found);
                    }
                    let at = source.line(state.declaration.name.span.start);
                    let found = self
                        .compile_state_item(source, &class_path, state)
                        .map_err(source.locate(at))?;
                    depends.extend(found);
                }
            }
        }
        // The dependencies, each with its class's script text's checksum.
        let mut list = Vec::new();
        for (i, path) in depends.iter().enumerate() {
            let class = self.object(path)?;
            let crc = self.script_crc(path);
            list.push(usagi_pkg::Dependency {
                class,
                deep: u32::from(i < 2),
                script_text_crc: crc,
            });
        }
        work.record.with(|c| c.dependencies = list);
        Ok(())
    }

    /// A source's text as UCC imports it, worked out once.
    fn class_text(&self, source: &Source) -> Arc<crate::import::ClassText> {
        let mut texts = self.class_texts.lock().expect("the class texts");
        Arc::clone(
            texts
                .entry(source.text.as_ptr() as usize)
                .or_insert_with(|| Arc::new(crate::import::class_text(&source.text))),
        )
    }

    /// Works out every source's script text and positions in it, all at
    /// once, as they depend on the source alone.
    fn prepare_texts(&self, sources: &[Source]) {
        use rayon::prelude::*;
        let prepared: Vec<_> = sources
            .par_iter()
            .map(|source| {
                let text = Arc::new(crate::import::class_text(&source.text));
                let positions = Arc::new(crate::import::Positions::new(
                    &source.text,
                    &text.script_text,
                ));
                (source.text.as_ptr() as usize, text, positions)
            })
            .collect();
        let mut texts = self.class_texts.lock().expect("the class texts");
        let mut positions = self.positions.lock().expect("the positions");
        for (key, text, at) in prepared {
            texts.entry(key).or_insert(text);
            positions.entry(key).or_insert(at);
        }
    }

    /// Positions in a source's script text, worked out once.
    fn positions(&self, source: &Source) -> Arc<crate::import::Positions> {
        let key = source.text.as_ptr() as usize;
        if let Some(found) = self.positions.lock().expect("the positions").get(&key) {
            return Arc::clone(found);
        }
        let text = self.class_text(source);
        let positions = Arc::new(crate::import::Positions::new(
            &source.text,
            &text.script_text,
        ));
        self.positions
            .lock()
            .expect("the positions")
            .insert(key, Arc::clone(&positions));
        positions
    }

    /// The checksum of a class's script text: from this package's source
    /// if it's one of its classes, else from the compiled package's.
    fn script_crc(&self, path: &str) -> u32 {
        let key = path.to_lowercase();
        if let Some(&crc) = self.script_crcs.lock().expect("the checksums").get(&key) {
            return crc;
        }
        let crc = self.script_crc_uncached(path);
        self.script_crcs
            .lock()
            .expect("the checksums")
            .insert(key, crc);
        crc
    }

    fn script_crc_uncached(&self, path: &str) -> u32 {
        if path.eq_ignore_ascii_case("core.class") {
            return 0;
        }
        if let Some((package, name)) = path.split_once('.') {
            if package.eq_ignore_ascii_case(&self.name) {
                if let Some(source) = self.sources.get(&name.to_lowercase()) {
                    return usagi_pkg::str_crc(&self.class_text(source).script_text);
                }
            }
        }
        compiled_script_crc(&self.packages, path)
    }

    /// A function takes the network flags of the one it overrides, which its
    /// class's replication (or that class's) has given it by now.
    fn inherit_net(&mut self, work: &FnWork<'a>) -> Result<()> {
        match &work.overridden {
            Some(overridden) => self.inherit_net_from(&work.slot, overridden)?,
            None => {}
        }
        if let ObjectRef::Export(e) = work.added.object {
            self.net_done.insert(e);
        }
        Ok(())
    }

    /// A function takes the replication flags of the one it overrides
    /// (`CompileSecondPass`).
    fn inherit_net_from(
        &mut self,
        slot: &Slot<usagi_pkg::Function>,
        overridden: &usagi_pkg::FunctionDecl,
    ) -> Result<()> {
        // The function it overrides may be one of this package's, whose
        // replication an earlier class's second pass has just set.
        let scope = &overridden.scope;
        let package = if scope.package.name.eq_ignore_ascii_case(&self.name) {
            if self.net_dirty {
                self.synced = false;
                self.net_dirty = false;
            }
            self.sync()?;
            self.packages
                .get(&self.name)
                .unwrap_or_else(|| Arc::clone(&scope.package))
        } else {
            Arc::clone(&scope.package)
        };
        let flags = package
            .native_start(scope.export)
            .ok()
            .and_then(|start| {
                package
                    .read_native::<usagi_pkg::Function>(scope.export, start)
                    .ok()
            })
            .map_or(0, |(f, _)| f.flags);
        let mut net = flags & (FUNC_NET | FUNC_NET_RELIABLE);
        // A function of this package that the second pass hasn't reached yet
        // has only the flags its class's replication gave it.
        if scope.package.name.eq_ignore_ascii_case(&self.name)
            && !self.net_done.contains(&scope.export)
            && !self.replicated.contains(&scope.export)
        {
            net = 0;
        }
        if net != 0 {
            slot.with(|f| {
                f.flags |= net;
                f.rep_offset.get_or_insert(0xFFFF);
            });
            self.net_dirty = true;
        }
        Ok(())
    }

    /// A function's locals, which follow its parameters.
    fn add_locals(
        &mut self,
        source: &Source,
        env: &Env,
        class: &Scope,
        (class_object, class_fields, class_record): (ObjectRef, &mut Vec<Added>, &Slot<Class>),
        work: &mut FnWork<'a>,
        anchor: ObjectRef,
    ) -> Result<()> {
        let program = &source.program;
        let Some(body) = &work.declaration.body else {
            return Ok(());
        };
        let mut seen_code = false;
        for statement in &body.statements {
            if matches!(
                statement,
                usagi_core::ast::FunctionBodyStatement::CodeStatement(_)
            ) {
                seen_code = true;
            }
            if let usagi_core::ast::FunctionBodyStatement::ConstDeclaration(c) = statement {
                // A constant in a function belongs to the class, and is made
                // where the function's declaration is parsed.
                if seen_code {
                    continue;
                }
                self.make_const(
                    source,
                    c,
                    (class_object, class_fields, class_record),
                    Some((work.added.object, anchor)),
                )?;
                continue;
            }
            let usagi_core::ast::FunctionBodyStatement::LocalDeclaration(local) = statement else {
                continue;
            };
            let mut constant = |n: &str| const_value(program, env, class, n);
            let mut array_count = |n: &str| array_count_value(program, env, class, n);
            let headers = crate::declare::names_to_headers(
                &local.names,
                0,
                None,
                false,
                false,
                &mut constant,
                &mut array_count,
            )?;
            for (header, name) in headers.iter().zip(&local.names) {
                let (added, _) = self.property(
                    env,
                    class,
                    work.added.object,
                    header,
                    &local.type_,
                    name.data.size.is_some(),
                )?;
                work.children.push(added);
                chain(&work.children);
                let first = work.children[0].object;
                work.slot.with(|f| f.structure.children = first);
            }
        }
        // What the code declares after its first command is made when the
        // second pass compiles it.
        for c in crate::declare::late_consts(work.declaration) {
            let at =
                self.make_const(source, c, (class_object, class_fields, class_record), None)?;
            self.late.insert(at);
        }
        Ok(())
    }

    /// A constant a function's code declares: the class's, as UCC makes it.
    /// With `function`, it's made where that function is declared. Its export
    /// comes back.
    fn make_const(
        &mut self,
        source: &Source,
        c: &usagi_core::ast::AstNode<usagi_core::ast::ConstDeclaration>,
        (class_object, class_fields, class_record): (ObjectRef, &mut Vec<Added>, &Slot<Class>),
        function: Option<(ObjectRef, ObjectRef)>,
    ) -> Result<usize> {
        self.types_dirty = true;
        let header = const_header(&source.text, &c.data)?;
        let class_ref = self.core("Const")?;
        let (added, _) = self.add_field(
            class_ref,
            class_object,
            &header.name,
            OBJECT_FLAGS & !RF_PUBLIC,
            Const {
                field: PkgField::default(),
                value: fstring(&header.value),
            },
        )?;
        let ObjectRef::Export(at) = added.object else {
            unreachable!("a field is an export")
        };
        match function {
            Some((ObjectRef::Export(function), anchor)) => {
                self.function_of.insert(at, function);
                // The class's children list the newest first: a constant made
                // while its function's declaration was parsed is just before
                // that function (or its state), and those made earlier.
                self.anchored.insert(at, anchor);
                let mut place = class_fields
                    .iter()
                    .position(|a| a.object == anchor)
                    .unwrap_or(0);
                while place > 0
                    && matches!(class_fields[place - 1].object, ObjectRef::Export(e)
                        if self.anchored.get(&e) == Some(&anchor))
                {
                    place -= 1;
                }
                class_fields.insert(place, added);
            }
            _ => class_fields.insert(0, added),
        }
        relink(class_fields, class_record);
        Ok(at)
    }

    /// A function's locals and code. The classes its code uses come back.
    fn compile_function_item(
        &mut self,
        source: &Source,
        class_path: &str,
        state: Option<&str>,
        work: &mut FnWork<'a>,
    ) -> Result<Vec<String>> {
        let declaration = work.declaration;
        let name = &declaration.name.string;
        let env = self.env()?;
        let class = env.class(class_path)?;
        let scope = match state {
            Some(state) => env.packages.find_state(&class, state),
            None => Some(class.clone()),
        };
        let Some(scope) = scope else {
            bail!("state isn't in the package");
        };
        let ObjectRef::Export(export) = work.added.object else {
            bail!("a function isn't an export");
        };
        let Some(function) = env
            .packages
            .own_functions(&scope)
            .and_then(|all| all.into_iter().find(|f| f.scope.export == export))
        else {
            bail!("function '{name}' isn't in the package");
        };
        let mut depends = Vec::new();
        let exprs = match &declaration.body {
            Some(_) => {
                let mut linker = BuildLinker::new(self);
                let result = match state {
                    None => crate::compile::compile_function(
                        &env,
                        &mut linker,
                        &class,
                        &function,
                        declaration,
                        &source.text,
                    ),
                    Some(state) => crate::compile::compile_state_function(
                        &env,
                        &mut linker,
                        &class,
                        state,
                        &function,
                        declaration,
                        &source.text,
                    ),
                };
                let (found, failure) = linker.finish();
                // Its file and line are added by the caller.
                let exprs = result?;
                if let Some(failure) = failure {
                    return Err(failure);
                }
                depends = found;
                exprs
            }
            // Declared but not defined: nothing to do, or for a native
            // function its parameters.
            None => {
                let mut exprs = Vec::new();
                if function.flags & FUNC_NATIVE != 0 {
                    for parameter in &work.children {
                        if parameter.property {
                            exprs.push(Expr::NativeParm(parameter.object));
                        }
                    }
                    exprs.push(Expr::Nothing);
                } else {
                    exprs.push(Expr::Return(Box::new(Expr::Nothing)));
                }
                exprs.push(Expr::EndOfScript);
                exprs
            }
        };
        let slot = work.slot.clone();
        self.code.push(Box::new(move || {
            slot.with(|f| {
                f.structure.script = usagi_pkg::script::Script { size: 0, exprs };
            });
        }));
        Ok(depends)
    }

    /// A state's code. The classes it uses come back.
    fn compile_state_item(
        &mut self,
        source: &Source,
        class_path: &str,
        work: &mut StateWork<'a>,
    ) -> Result<Vec<String>> {
        let env = self.env()?;
        let class = env.class(class_path)?;
        let mut linker = BuildLinker::new(self);
        let result = crate::compile::compile_state(
            &env,
            &mut linker,
            &class,
            work.declaration,
            &source.text,
        );
        let (found, failure) = linker.finish();
        // Its file and line are added by the caller.
        let code = result?;
        if let Some(failure) = failure {
            return Err(failure);
        }
        work.slot
            .with(|s| s.label_table_offset = code.label_table_offset);
        let slot = work.slot.clone();
        let exprs = code.exprs;
        self.code.push(Box::new(move || {
            slot.with(|s| {
                s.structure.script = usagi_pkg::script::Script { size: 0, exprs };
            });
        }));
        Ok(found)
    }

    /// The class's own record: its flags, config, GUID and the rest.
    fn finish_class(
        &mut self,
        source: &Source,
        object: ObjectRef,
        record: &Slot<Class>,
        held: &[(u32, Option<VarType>)],
    ) -> Result<()> {
        let program = &source.program;
        let env = self.env()?;
        let class_path = self.editor_path(object);
        let class = env.class(&class_path)?;
        let declaration = program
            .statements
            .iter()
            .find_map(|s| match &s.data {
                ProgramStatement::ClassDeclaration(c) => Some(&c.data),
                _ => None,
            })
            .expect("a class");
        let parent = env.superclass(&class);
        let parent_class = parent.as_ref().map(|p| {
            let (pr, _) = p.package.class(p.export).expect("the parent's record");
            let pk = &p.package;
            ParentClass {
                flags: pr.flags,
                config_name: pr
                    .config_name
                    .map(|n| pk.name(n.0 as usize).to_string())
                    .unwrap_or_default(),
                hide_categories: pr
                    .hide_categories
                    .as_ref()
                    .map(|h| {
                        h.iter()
                            .map(|n| pk.name(n.0 as usize).to_string())
                            .collect()
                    })
                    .unwrap_or_default(),
                native: pk.exports()[p.export].flags.0 & RF_NATIVE != 0,
            }
        });
        let uses = |flag: u32| {
            held.iter().any(|(f, t)| {
                f & flag != 0
                    || (flag != 0x4000
                        && t.as_ref()
                            .is_some_and(|t| type_has_flag(&env, t, flag, &|_| None)))
            })
        };
        let header = class_header(
            declaration,
            parent_class.as_ref(),
            |n| const_value(program, &env, &class, n),
            uses,
        )?;
        let within = match &declaration.within {
            Some(w) => match env.find_class_by_name(&class, &w.string) {
                Ok(c) => Some(env.path(&c)),
                Err(_) => bail!("Class '{}' not found", w.string),
            },
            None => match &parent {
                Some(p) => {
                    let (pr, _) = p.package.class(p.export).expect("the parent's record");
                    pr.within.and_then(|w| p.package.full_path(w))
                }
                None => Some("Core.Object".to_string()),
            },
        };
        let within = match within {
            Some(path) => self.object(&path)?,
            None => ObjectRef::Null,
        };
        let config = self.name_ref(&header.config_name);
        let hide: Vec<NameRef> = header
            .hide_categories
            .iter()
            .map(|c| self.name_ref(c))
            .collect();
        let defined = program.statements.iter().filter_map(|s| match &s.data {
            ProgramStatement::FunctionDeclaration(f) => Some(&f.data),
            _ => None,
        });
        let inherited = parent.as_ref().map_or(0, |p| {
            p.package
                .class(p.export)
                .map(|(r, _)| r.state.probe_mask)
                .unwrap_or(0)
        });
        let probe = crate::declare::probe_mask(defined, inherited);
        let [a, b, c, d] = header.guid;
        record.with(|r| {
            r.flags = header.flags;
            r.guid = Guid { a, b, c, d };
            r.within = Some(within);
            r.config_name = Some(config);
            r.hide_categories = Some(hide);
            r.state.probe_mask = probe;
        });
        self.synced = false;
        if header.native {
            self.editor
                .set_flags(object, ObjectFlags(CLASS_OBJECT_FLAGS | RF_NATIVE))
                .map_err(|e| crate::CompileError::new(e.to_string()))?;
        }
        Ok(())
    }

    /// A property: a variable of a class, or a member of a struct. Its
    /// flags, as the class sees them (with `CPF_NeedCtorLink`), come back.
    fn property(
        &mut self,
        env: &Env,
        class: &Scope,
        outer: ObjectRef,
        header: &VariableHeader,
        ty: &Type,
        sized: bool,
    ) -> Result<(Added, u32)> {
        let mut object_flags = OBJECT_FLAGS;
        if header.private {
            object_flags &= !(RF_PUBLIC | RF_PROTECTED);
            object_flags |= RF_FINAL;
        }
        if header.protected {
            object_flags |= RF_PROTECTED;
        }
        // A dynamic array has the array property and its element's.
        let dynamic = match ty {
            Type::Array(inner) if !sized => Some(inner.as_ref()),
            Type::Array(inner) => {
                return self.simple_property(env, class, outer, header, inner, object_flags);
            }
            _ => None,
        };
        let Some(inner_type) = dynamic else {
            return self.simple_property(env, class, outer, header, ty, object_flags);
        };
        let array_class = self.core("ArrayProperty")?;
        let category = self.name_ref(header.category.as_deref().unwrap_or("None"));
        let flags = header.flags
            | if header.flags & CPF_NATIVE == 0 {
                CPF_NEED_CTOR_LINK
            } else {
                0
            };
        let (mut added, slot) = self.add_field(
            array_class,
            outer,
            &header.name,
            object_flags,
            PropertyDecl {
                array_dim: header.array_dim,
                flags,
                category,
                kind: PropertyKind::Array {
                    inner: ObjectRef::Null,
                },
                ..PropertyDecl::default()
            },
        )?;
        let inner_header = VariableHeader {
            name: header.name.clone(),
            array_dim: 1,
            flags: header.flags & INNER_FLAGS,
            category: None,
            private: false,
            protected: false,
        };
        let (inner, _) = self.simple_property(
            env,
            class,
            added.object,
            &inner_header,
            inner_type,
            OBJECT_FLAGS,
        )?;
        slot.with(|p| {
            p.kind = PropertyKind::Array {
                inner: inner.object,
            }
        });
        added.property = true;
        Ok((added, flags))
    }

    fn simple_property(
        &mut self,
        env: &Env,
        class: &Scope,
        outer: ObjectRef,
        header: &VariableHeader,
        ty: &Type,
        object_flags: u32,
    ) -> Result<(Added, u32)> {
        let (class_name, kind, struct_scope) = self.kind_of(env, class, ty)?;
        let mut flags = header.flags;
        let ctor = match &kind {
            PropertyKind::Delegate { .. } => true,
            PropertyKind::Object { .. } => {
                (flags & CPF_EDIT_INLINE != 0 && flags & CPF_EXPORT_OBJECT != 0)
                    || flags & CPF_AUTOMATED != 0
            }
            PropertyKind::Str => flags & CPF_NATIVE == 0,
            PropertyKind::Struct { .. } => {
                flags & CPF_NATIVE == 0
                    && struct_scope
                        .as_ref()
                        .is_some_and(|s| struct_has_flag(env, s, CPF_NEED_CTOR_LINK))
            }
            _ => false,
        };
        if ctor {
            flags |= CPF_NEED_CTOR_LINK;
        }
        let class_ref = self.core(class_name)?;
        let category = self.name_ref(header.category.as_deref().unwrap_or("None"));
        let object_class = match &kind {
            PropertyKind::Object { class } => Some(*class),
            _ => None,
        };
        let (mut added, slot) = self.add_field(
            class_ref,
            outer,
            &header.name,
            object_flags,
            PropertyDecl {
                array_dim: header.array_dim,
                flags,
                category,
                kind,
                ..PropertyDecl::default()
            },
        )?;
        if let Some(class) = object_class {
            self.object_props.push((slot, class));
        }
        added.property = true;
        Ok((added, flags))
    }

    /// The kind of property a type is, with the objects it names.
    fn kind_of(
        &mut self,
        env: &Env,
        class: &Scope,
        ty: &Type,
    ) -> Result<(&'static str, PropertyKind, Option<Scope>)> {
        use usagi_core::ast::PodType;
        Ok(match ty {
            Type::Pod(pod) => match pod {
                PodType::Byte => (
                    "ByteProperty",
                    PropertyKind::Byte {
                        enumeration: ObjectRef::Null,
                    },
                    None,
                ),
                PodType::Int => ("IntProperty", PropertyKind::Int, None),
                PodType::Float => ("FloatProperty", PropertyKind::Float, None),
                PodType::String => ("StrProperty", PropertyKind::Str, None),
                PodType::Name => ("NameProperty", PropertyKind::Name, None),
                PodType::Bool => ("BoolProperty", PropertyKind::Bool, None),
            },
            Type::Array(_) => bail!("An array of arrays can't be declared"),
            Type::Class(meta) => {
                let found = match env.find_cls_by_name(class, &meta.data.string) {
                    Ok(found) => found,
                    Err(_) => bail!(
                        "'class': Limitor '{}' is not a class name",
                        meta.data.string
                    ),
                };
                let meta_class = self.object(&env.cls_path(&found))?;
                let class = self.core("Class")?;
                (
                    "ClassProperty",
                    PropertyKind::Class { class, meta_class },
                    None,
                )
            }
            Type::Enum(declaration) => {
                let name = &declaration.data.name.string;
                match env.find_type_field(class, name)? {
                    Some(Field::Enum(found)) => {
                        let enumeration = self.object(&env.path(&found))?;
                        ("ByteProperty", PropertyKind::Byte { enumeration }, None)
                    }
                    _ => bail!("Unrecognized type '{name}'"),
                }
            }
            Type::Struct(declaration) => {
                let name = &declaration.data.name.string;
                match env.find_type_field(class, name)? {
                    Some(Field::Struct(found)) => {
                        let structure = self.object(&env.path(&found))?;
                        (
                            "StructProperty",
                            PropertyKind::Struct { structure },
                            Some(found),
                        )
                    }
                    _ => bail!("Unrecognized type '{name}'"),
                }
            }
            Type::Identifier(name) => {
                if name.string.eq_ignore_ascii_case("class") {
                    let meta_class = self.core("Object")?;
                    let class = self.core("Class")?;
                    return Ok((
                        "ClassProperty",
                        PropertyKind::Class { class, meta_class },
                        None,
                    ));
                }
                if name.string.eq_ignore_ascii_case("pointer") {
                    return Ok(("PointerProperty", PropertyKind::Pointer, None));
                }
                let (owner, member) = match name.string.split_once('.') {
                    Some((owner, member)) => (Some(owner), member),
                    None => (None, name.string.as_str()),
                };
                let mut scope = class.clone();
                let fresh;
                let mut env = env;
                match owner {
                    Some(owner) => match env.find_class_by_name(class, owner) {
                        Ok(found) => {
                            scope = found;
                            // The class it names may not have its types yet.
                            if let Some((source, object, record)) =
                                self.todo.remove(&owner.to_lowercase())
                            {
                                self.declarations(source, object, &record)?;
                                fresh = self.env()?;
                                env = &fresh;
                                scope = env.find_class_by_name(class, owner)?;
                            }
                        }
                        Err(_) => bail!("Unrecognized type '{}'", name.string),
                    },
                    None => {
                        if let Ok(found) = env.find_cls_by_name(class, member) {
                            let class = self.object(&env.cls_path(&found))?;
                            return Ok(("ObjectProperty", PropertyKind::Object { class }, None));
                        }
                    }
                }
                match env.find_type_field(&scope, member)? {
                    Some(Field::Enum(found)) => {
                        let enumeration = self.object(&env.path(&found))?;
                        ("ByteProperty", PropertyKind::Byte { enumeration }, None)
                    }
                    Some(Field::Struct(found)) => {
                        let structure = self.object(&env.path(&found))?;
                        (
                            "StructProperty",
                            PropertyKind::Struct { structure },
                            Some(found),
                        )
                    }
                    _ => bail!("Unrecognized type '{}'", name.string),
                }
            }
        })
    }
}

/// What the element of a dynamic array takes of the variable's flags
/// (`CPF_PropagateToArrayInner`).
const INNER_FLAGS: u32 = crate::declare::CPF_EXPORT_OBJECT
    | crate::declare::CPF_EDIT_INLINE
    | crate::declare::CPF_EDIT_INLINE_USE
    | crate::declare::CPF_EDIT_INLINE_NOTIFY
    | crate::declare::CPF_LOCALIZED
    | crate::declare::CPF_EDIT_CONST
    | crate::declare::CPF_CACHE;

/// The value of an integer constant, as the class sees it.
/// The checksum of the script text of the class at `path` in the compiled
/// packages: 0 if there's no such class, or it has no text.
pub(crate) fn compiled_script_crc(packages: &Packages, path: &str) -> u32 {
    let Some(scope) = packages.class_scope(path) else {
        return 0;
    };
    let Ok((record, _)) = scope.package.class(scope.export) else {
        return 0;
    };
    let ObjectRef::Export(i) = record.state.structure.script_text else {
        return 0;
    };
    let Ok(start) = scope.package.native_start(i) else {
        return 0;
    };
    match scope.package.read_native::<TextBuffer>(i, start) {
        Ok((text, _)) => usagi_pkg::str_crc(&text.text.text()),
        Err(_) => 0,
    }
}

fn const_value(program: &Program, env: &Env, class: &Scope, name: &str) -> Option<i32> {
    for statement in &program.statements {
        if let ProgramStatement::ConstDeclaration(c) = &statement.data {
            if c.data.name.string.eq_ignore_ascii_case(name) {
                if let usagi_core::ast::Literal::Numeric(n) = &c.data.value.data {
                    if let usagi_core::ast::NumericLiteral::Integer(i) = n.data {
                        return Some(i);
                    }
                }
            }
        }
    }
    match env.find_field(class, name) {
        Ok(Some(Field::Const(text))) => text.trim().parse().ok(),
        _ => None,
    }
}

/// The size of the class's variable `name`, for `ArrayCount(name)` in an
/// array's size: 1 if it isn't an array. The class's own declarations come
/// first (they may not be in `env` yet), then the classes it extends.
fn array_count_value(program: &Program, env: &Env, class: &Scope, name: &str) -> Option<i32> {
    use usagi_core::ast::VarSize;
    for statement in &program.statements {
        let ProgramStatement::VarDeclaration(v) = &statement.data else {
            continue;
        };
        for var in &v.data.names {
            if !var.data.identifier.data.string.eq_ignore_ascii_case(name) {
                continue;
            }
            return match var.data.size.as_ref().map(|s| &s.data) {
                None => Some(1),
                Some(VarSize::IntegerLiteral(n)) => match n.data {
                    usagi_core::ast::NumericLiteral::Integer(i) => Some(i),
                    usagi_core::ast::NumericLiteral::Float(_) => None,
                },
                Some(VarSize::Identifier(c)) => const_value(program, env, class, &c.data.string),
                // Not itself: `var int A[ArrayCount(A)]` would never end.
                Some(VarSize::ArrayCount(other))
                    if !other.data.string.eq_ignore_ascii_case(name) =>
                {
                    array_count_value(program, env, class, &other.data.string)
                }
                Some(VarSize::ArrayCount(_)) => None,
            };
        }
    }
    match env.find_field(class, name) {
        Ok(Some(Field::Property(_, decl))) => Some(decl.array_dim),
        _ => None,
    }
}

/// Whether the class named `name` has auto-instanced properties.
fn parent_name(source: &Source) -> Option<String> {
    source
        .program
        .statements
        .iter()
        .find_map(|s| match &s.data {
            ProgramStatement::ClassDeclaration(c) => {
                c.parent_class.as_ref().map(|p| p.string.clone())
            }
            _ => None,
        })
}

fn class_name_of(source: &Source) -> Option<String> {
    source
        .program
        .statements
        .iter()
        .find_map(|s| match &s.data {
            ProgramStatement::ClassDeclaration(c) => Some(c.name.string.clone()),
            _ => None,
        })
}

fn sources_named(sources: &[Source], name: &str) -> bool {
    sources
        .iter()
        .any(|s| class_name_of(s).is_some_and(|n| n.eq_ignore_ascii_case(name)))
}

/// The class of an object of a package of the game, as an import names it.
fn class_of(packages: &Packages, package: &str, export: usize) -> (String, String) {
    let Some(loaded) = packages.get(package) else {
        return ("Core".to_string(), "Class".to_string());
    };
    match loaded.full_path(loaded.exports()[export].class) {
        Some(path) => match path.split_once('.') {
            Some((p, n)) => (p.to_string(), n.to_string()),
            None => ("Core".to_string(), path),
        },
        None => ("Core".to_string(), "Class".to_string()),
    }
}

/// A string as the engine stores it: Latin-1 if every character fits, else
/// UTF-16, with the null that ends it.
fn fstring(text: &str) -> FString {
    if text.chars().all(|c| (c as u32) < 0x100) {
        let mut bytes: Vec<u8> = text.chars().map(|c| c as u8).collect();
        bytes.push(0);
        FString::Latin1(bytes)
    } else {
        let mut units: Vec<u16> = text.encode_utf16().collect();
        units.push(0);
        FString::Utf16(units)
    }
}

/// The export of the class at `path` in this package.
fn class_object_of(paths: &HashMap<String, ObjectRef>, path: &str) -> ObjectRef {
    paths
        .get(&path.to_lowercase())
        .copied()
        .unwrap_or(ObjectRef::Null)
}

/// The byte offset just after the `;` that ends a function's declaration
/// with no body, given where its name ends.
fn declaration_end(text: &str, from: usize) -> usize {
    match text.get(from..).and_then(|rest| rest.find(';')) {
        Some(at) => from + at,
        None => from,
    }
}

const FUNC_PRIVATE: u32 = 0x0004_0000;
const FUNC_DELEGATE: u32 = 0x0010_0000;

const FUNC_NATIVE: u32 = 0x0000_0400;

/// The linker of a package being built: it finds objects by path, adding
/// imports, and notes what the code depends on.
struct BuildLinker<'b, 'a> {
    builder: &'b mut Builder<'a>,
    depends: Vec<String>,
    failure: Option<crate::CompileError>,
    muted: bool,
}

impl<'b, 'a> BuildLinker<'b, 'a> {
    fn new(builder: &'b mut Builder<'a>) -> Self {
        BuildLinker {
            builder,
            depends: Vec::new(),
            failure: None,
            muted: false,
        }
    }

    /// What the code depended on, and what went wrong with an object it
    /// named.
    fn finish(self) -> (Vec<String>, Option<crate::CompileError>) {
        (self.depends, self.failure)
    }
}

impl crate::Linker for BuildLinker<'_, '_> {
    fn object(&mut self, path: &str) -> ObjectRef {
        if self.muted {
            return ObjectRef::Null;
        }
        match self.builder.object(path) {
            Ok(object) => object,
            Err(e) => {
                self.failure.get_or_insert(e);
                ObjectRef::Null
            }
        }
    }

    fn name(&mut self, name: &str) -> NameRef {
        if self.muted {
            return NameRef(0);
        }
        self.builder.name_ref(name)
    }

    fn depend(&mut self, class: &str) {
        // Dependencies are kept: UCC's retry drops the code, not these.
        self.depends.push(class.to_string());
    }

    fn mute(&mut self, on: bool) {
        self.muted = on;
    }
}

/// Whether `found` is the path `lower` itself.
fn package_exact(lower: &str, found: &str) -> bool {
    lower == found
}

/// Where the next token starts: past the white space from `at`.
fn skip_space(text: &str, at: usize) -> usize {
    let rest = text.get(at..).unwrap_or("");
    at + (rest.len() - rest.trim_start().len())
}

/// What the exports' data does with the references it writes.
type Hooks = Arc<Mutex<Option<Arc<dyn SaveHooks>>>>;

/// Counts how often each object and name is written.
struct Counter {
    exports: Mutex<Vec<u32>>,
    imports: Mutex<Vec<u32>>,
    names: Mutex<Vec<u32>>,
    /// Each import's outer.
    outers: Vec<ObjectRef>,
}

impl Counter {
    fn new(editor: &usagi_pkg::PackageEditor) -> Counter {
        Counter {
            exports: Mutex::new(vec![0; editor.exports().len()]),
            imports: Mutex::new(vec![0; editor.imports().len()]),
            names: Mutex::new(vec![0; editor.names().len()]),
            outers: editor.imports().iter().map(|i| i.outer).collect(),
        }
    }

    /// An object is used, and so is each package it's in if it isn't one of
    /// the package's own (`FArchiveSaveTagImports`).
    fn object(&self, object: ObjectRef) {
        match object {
            ObjectRef::Null => {}
            ObjectRef::Export(i) => self.exports.lock().expect("counts")[i] += 1,
            ObjectRef::Import(mut i) => {
                let mut imports = self.imports.lock().expect("counts");
                loop {
                    imports[i] += 1;
                    match self.outers[i] {
                        ObjectRef::Import(outer) => i = outer,
                        _ => break,
                    }
                }
            }
        }
    }

    fn counts(&self) -> (Vec<u32>, Vec<u32>, Vec<u32>) {
        (
            self.exports.lock().expect("counts").clone(),
            self.imports.lock().expect("counts").clone(),
            self.names.lock().expect("counts").clone(),
        )
    }
}

impl SaveHooks for Counter {
    fn object(&self, object: ObjectRef) -> ObjectRef {
        Counter::object(self, object);
        object
    }

    fn name(&self, name: NameRef) -> NameRef {
        self.names.lock().expect("counts")[name.0 as usize] += 1;
        name
    }
}

/// Writes references to the tables as they are after sorting.
struct Remap(Reorder);

impl SaveHooks for Remap {
    fn object(&self, object: ObjectRef) -> ObjectRef {
        self.0.object(object)
    }

    fn name(&self, name: NameRef) -> NameRef {
        self.0.name(name)
    }
}

/// A class's package, and the package names it and its superclasses give a
/// stub's package imports.
type Chain = (Arc<usagi_pkg::Package>, Arc<Vec<String>>);

/// Class `scope`'s package's name, and the names of the packages it
/// imports (`package_imports`), in order.
fn class_imports(scope: &Scope) -> Vec<String> {
    let mut names = vec![scope.package.name.clone()];
    if let Ok((record, _)) = scope.package.class(scope.export) {
        for n in record.package_imports {
            names.push(scope.package.name(n.0 as usize).to_string());
        }
    }
    names
}
