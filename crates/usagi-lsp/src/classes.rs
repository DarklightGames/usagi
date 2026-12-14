//! Names a document's own symbol table can't resolve: what it inherits, other
//! objects' members, and other classes. They're found in the project's
//! source, which is read lazily: only the classes a lookup walks into are
//! parsed, and each is kept until its file changes.
//!
//! - **The index** of class names is a folder listing of each source root's
//!   packages (`<root>/<Package>/Classes/<Class>.uc`), the mod's first, with
//!   nothing parsed. It's listed again when a root or a `Classes` folder
//!   changes.
//! - **A lookup** builds a [`Project`] of the document's own table and the
//!   classes loaded so far, and uses its rules (`Project::lookup`,
//!   `typing::type_of`). Where the chain of parents of a class it needs is
//!   missing a class, it loads that class from the index and builds the
//!   project again, until the lookup's answer is known.
//!
//! Classes that have no source (only compiled packages) aren't found yet.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use usagi_core::lexer::Token;
use usagi_core::operators::Precedences;
use usagi_core::project::{ClassId, Declaration, Origin, Parent, Project};
use usagi_core::symbols::{MemberOf, MemberUse, Namespace, ReferenceKind, ScopeKind, SymbolTable};
use usagi_core::symbols::{Operand, SymbolKind, TypeRef, UnresolvedUse};
use usagi_core::typing::{Typed, type_of};
use usagi_runtime::game::find_ci;

use crossbeam_channel::{Receiver, Sender};
use lsp_server::{Message, Response};
use lsp_types::{Hover, HoverContents, Location, MarkupContent, MarkupKind, Uri};

use crate::document::Document;
use crate::navigation::describe;
use crate::semantic::{Class, Kind, symbol_class};
use crate::worker::{Classified, Done, Resolve, Want};

/// What the lookups thread is asked, with the game's source roots (the
/// mod's first) and how its operators group.
pub enum Ask {
    /// Hover or go-to-definition, answered to the editor.
    Resolve {
        job: Box<Resolve>,
        roots: Vec<PathBuf>,
        precedences: Precedences,
    },
    /// What the names a document uses but doesn't declare are, for
    /// highlighting: answered to the main loop.
    Classify {
        uri: Uri,
        version: i32,
        path: PathBuf,
        roots: Vec<PathBuf>,
        precedences: Precedences,
        table: Box<SymbolTable>,
    },
    /// A name being typed in code (`A.`), answered to the editor.
    Complete {
        job: Box<crate::members::Complete>,
        roots: Vec<PathBuf>,
        precedences: Precedences,
    },
    /// The details of an item of the last completion list.
    ResolveItem {
        id: lsp_server::RequestId,
        item: Box<lsp_types::CompletionItem>,
    },
    /// Read a class and its parents, so that a document that extends it
    /// finds them read when it's first asked.
    Warm {
        roots: Vec<PathBuf>,
        precedences: Precedences,
        class: String,
    },
}

/// Starts the thread that looks names up in the project's classes, with
/// the parser's large stack. It runs until `asked` is closed.
pub fn spawn(
    asked: Receiver<Ask>,
    client: Sender<Message>,
    done: Sender<Done>,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("usagi-lsp-classes".to_string())
        .stack_size(usagi_core::STACK_SIZE)
        .spawn(move || {
            let mut classes = Classes::default();
            while let Ok(ask) = asked.recv() {
                match ask {
                    Ask::Resolve {
                        job,
                        roots,
                        precedences,
                    } => {
                        let response = classes.answer(*job, &roots, &precedences);
                        let _ = client.send(response.into());
                    }
                    Ask::Classify {
                        uri,
                        version,
                        path,
                        roots,
                        precedences,
                        table,
                    } => {
                        let current = Current {
                            path,
                            tree: Some((&table, &[], "")),
                        };
                        let mut uses = table.unresolved_uses().to_vec();
                        uses.extend(crate::navigation::default_uses(&table));
                        let classes = classes.classify(&roots, &precedences, &current, &uses);
                        let _ = done.send(Done::Classified(Classified {
                            uri,
                            version,
                            classes,
                        }));
                    }
                    Ask::Complete {
                        job,
                        roots,
                        precedences,
                    } => {
                        let response =
                            crate::members::answer(&mut classes, *job, &roots, &precedences);
                        let _ = client.send(response.into());
                    }
                    Ask::ResolveItem { id, item } => {
                        let response = crate::members::resolve(&classes, id, *item);
                        let _ = client.send(response.into());
                    }
                    Ask::Warm {
                        roots,
                        precedences,
                        class,
                    } => {
                        let current = Current {
                            path: PathBuf::new(),
                            tree: None,
                        };
                        classes.resolve(&roots, &precedences, &current, &Target::Class(class));
                    }
                }
            }
        })
        .expect("the lookups thread starts")
}

/// What a name the document's own table can't resolve may be.
#[derive(Debug, Clone)]
pub enum Target {
    /// A name used in code that the file doesn't declare: an inherited one.
    Use(UnresolvedUse),
    /// A member of something other than `Self`.
    Member(MemberUse),
    /// A name `defaultproperties` assigns inside another value.
    Default(usagi_core::symbols::DefaultMember),
    /// A word that may name a class.
    Class(String),
    /// A struct or enum named with its class (`Class.Name`).
    Type { class: String, name: String },
}

/// A class's source, parsed.
pub struct Source {
    pub table: SymbolTable,
    pub comments: Vec<Range<usize>>,
    pub document: Document,
}

/// The document the lookup is for: its path, and its last tree's table, its
/// comments and the text it was parsed from, if it has one.
pub struct Current<'a> {
    pub path: PathBuf,
    pub tree: Option<(&'a SymbolTable, &'a [Range<usize>], &'a str)>,
}

/// Where a declaration is: in the document's last tree, or in a class's
/// source (with its document, for positions).
pub enum Place {
    Current(Range<usize>),
    File(PathBuf, Arc<Source>, Range<usize>),
}

pub struct Found {
    /// A function's declaration on one line, for signature help.
    pub signature: Option<String>,
    pub place: Place,
    /// What it is, as Markdown.
    pub markdown: String,
}

/// The class files under some source roots, by class name in lowercase,
/// with the index of their root.
pub(crate) struct Index {
    watched: Vec<(PathBuf, Option<SystemTime>)>,
    pub(crate) by_name: HashMap<String, Vec<(usize, PathBuf)>>,
}

pub(crate) fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

impl Index {
    pub(crate) fn new(roots: &[PathBuf]) -> Index {
        let mut index = Index {
            watched: Vec::new(),
            by_name: HashMap::new(),
        };
        for (i, root) in roots.iter().enumerate() {
            index.watched.push((root.clone(), modified(root)));
            let packages = std::fs::read_dir(root).into_iter().flatten().flatten();
            let mut packages: Vec<PathBuf> = packages.map(|e| e.path()).collect();
            packages.sort();
            for package in packages {
                let Some(classes) = find_ci(&package, "Classes").filter(|c| c.is_dir()) else {
                    continue;
                };
                index.watched.push((classes.clone(), modified(&classes)));
                let files = std::fs::read_dir(&classes).into_iter().flatten().flatten();
                let mut files: Vec<PathBuf> = files.map(|e| e.path()).collect();
                files.sort();
                for file in files {
                    let is_class = file
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("uc"));
                    if let (true, Some(stem)) = (is_class, file.file_stem()) {
                        let name = stem.to_string_lossy().to_lowercase();
                        index.by_name.entry(name).or_default().push((i, file));
                    }
                }
            }
        }
        index
    }

    /// Every class file, with the index of its root.
    pub(crate) fn files(&self) -> impl Iterator<Item = (usize, &PathBuf)> {
        (self.by_name.values().flatten()).map(|(root, path)| (*root, path))
    }

    pub(crate) fn is_current(&self) -> bool {
        self.watched
            .iter()
            .all(|(path, time)| modified(path) == *time)
    }
}

/// The package a class file is in: the folder above its `Classes` folder.
pub(crate) fn package_of(path: &Path) -> Option<String> {
    let package = path.parent()?.parent()?;
    Some(package.file_name()?.to_string_lossy().into_owned())
}

/// What the worker keeps between lookups.
#[derive(Default)]
pub struct Classes {
    /// The last completion list's number, and each item's details.
    pub(crate) completed: (u64, Vec<(Option<String>, Option<String>)>),
    indexes: HashMap<Vec<PathBuf>, Arc<Index>>,
    parsed: HashMap<PathBuf, (Option<SystemTime>, Arc<Source>)>,
}

impl Classes {
    fn index(&mut self, roots: &[PathBuf]) -> Arc<Index> {
        if let Some(index) = self.indexes.get(roots).filter(|i| i.is_current()) {
            return index.clone();
        }
        let index = Arc::new(Index::new(roots));
        self.indexes.insert(roots.to_vec(), index.clone());
        index
    }

    /// The class at `path`, parsed, if it parses.
    fn source(&mut self, path: &Path, precedences: &Precedences) -> Option<Arc<Source>> {
        let time = modified(path);
        if let Some((_, source)) = self.parsed.get(path).filter(|(t, _)| *t == time) {
            return Some(source.clone());
        }
        let text = usagi_core::source::decode(&std::fs::read(path).ok()?);
        let options = usagi_core::ParseOptions::default();
        let result =
            usagi_core::parse_program_with_precedences(&text, &options, precedences).ok()?;
        let source = Arc::new(Source {
            table: result.symbols,
            comments: result.comments,
            document: Document::new(text, 0),
        });
        self.parsed
            .insert(path.to_path_buf(), (time, source.clone()));
        Some(source)
    }

    /// The answer to a hover or go-to-definition.
    fn answer(&mut self, job: Resolve, roots: &[PathBuf], precedences: &Precedences) -> Response {
        let current = Current {
            path: job.path.clone().unwrap_or_default(),
            tree: (job.tree.as_ref())
                .map(|(tree, text)| (&tree.symbols, tree.comments.as_slice(), &**text)),
        };
        let found = self.resolve(roots, precedences, &current, &job.target);
        let now = Document::new(job.text, 0);
        let Some(found) = found else {
            return Response::new_ok(job.id, ());
        };
        match job.want {
            Want::Hover => Response::new_ok(
                job.id,
                Hover {
                    contents: HoverContents::Markup(MarkupContent {
                        kind: MarkupKind::Markdown,
                        value: found.markdown,
                    }),
                    range: Some(now.range(job.name)),
                },
            ),
            Want::Signature(active) => Response::new_ok(
                job.id,
                found
                    .signature
                    .map(|label| crate::signature::help(label, active)),
            ),
            Want::Definition => {
                let location = match found.place {
                    Place::Current(span) => (job.edits.forward_span(span))
                        .map(|span| Location::new(job.uri, now.range(span))),
                    Place::File(path, source, span) => crate::path_to_uri(&path)
                        .map(|uri| Location::new(uri, source.document.range(span))),
                };
                Response::new_ok(job.id, location)
            }
        }
    }

    /// Finds what `target` names, for the document `current`, in the source
    /// under `roots` (the mod's first).
    pub fn resolve(
        &mut self,
        roots: &[PathBuf],
        precedences: &Precedences,
        current: &Current,
        target: &Target,
    ) -> Option<Found> {
        self.session(roots, precedences, current).resolve(target)
    }

    /// What the names the document uses but doesn't declare are, by where
    /// each starts, for highlighting: those found in its parents, or as a
    /// value of another class's enum.
    pub fn classify(
        &mut self,
        roots: &[PathBuf],
        precedences: &Precedences,
        current: &Current,
        uses: &[UnresolvedUse],
    ) -> Vec<(usize, Class)> {
        let mut session = self.session(roots, precedences, current);
        let mut classes = Vec::new();
        for used in uses {
            let class = match session.use_declaration(used) {
                Some(found) => symbol_class(&session.project.symbol(found).kind),
                // A class (`super(TeamGame)`, a cast), if the project has one.
                None if session
                    .index
                    .by_name
                    .contains_key(&used.name.to_lowercase()) =>
                {
                    (Kind::Class, 0)
                }
                None => continue,
            };
            classes.push((used.span.start, class));
        }
        classes
    }

    pub(crate) fn session<'a>(
        &'a mut self,
        roots: &[PathBuf],
        precedences: &'a Precedences,
        current: &'a Current<'a>,
    ) -> Session<'a> {
        let index = self.index(roots);
        let mut session = Session {
            classes: self,
            index,
            precedences,
            current,
            files: Vec::new(),
            sources: HashMap::new(),
            tried: HashSet::new(),
            project: Project::build(Vec::new()),
            enum_values: None,
            current_tokens: OnceCell::new(),
        };
        if let Some((table, ..)) = current.tree {
            let root = roots
                .iter()
                .position(|r| current.path.starts_with(r))
                .unwrap_or(0);
            let origin = Origin {
                root,
                package: package_of(&current.path),
                path: current.path.clone(),
            };
            if let Some(class) = table.class() {
                // The file is the class: the one on disk is older.
                session.tried.insert(class.name.to_lowercase());
            }
            session.files.push((origin, table.clone()));
            session.rebuild();
        }
        session
    }
}

pub(crate) struct Session<'a> {
    classes: &'a mut Classes,
    pub(crate) index: Arc<Index>,
    precedences: &'a Precedences,
    current: &'a Current<'a>,
    files: Vec<(Origin, SymbolTable)>,
    /// The classes loaded, each with its tokens once its declarations are
    /// shown. Tokens take several times the text's memory and lexing is
    /// quick, so they're kept for one lookup, not with the parse.
    sources: HashMap<PathBuf, (Arc<Source>, OnceCell<Vec<Token>>)>,
    /// The classes looked for in the index, in lowercase.
    tried: HashSet<String>,
    pub(crate) project: Project,
    /// The values of the enums of the classes the document declares things
    /// with, by name in lowercase, once they're needed.
    enum_values: Option<HashMap<String, Declaration>>,
    /// The document's tree's text's tokens, once they're needed.
    current_tokens: OnceCell<Vec<Token>>,
}

/// The class a type names, if it's a class or an object of one.
fn class_name(type_: &TypeRef) -> Option<&str> {
    match type_ {
        TypeRef::Named(name) | TypeRef::Class(name) => Some(name),
        TypeRef::Array(inner) => class_name(inner),
        TypeRef::Pod(_) => None,
    }
}

impl Session<'_> {
    fn rebuild(&mut self) {
        self.project = Project::build(self.files.clone());
    }

    /// Loads the class `name` from the index, the first time it's asked
    /// for, and builds the project again. Whether anything was loaded.
    fn load(&mut self, name: &str) -> bool {
        let loaded = self.add(name);
        if loaded {
            self.rebuild();
        }
        loaded
    }

    /// Adds the class `name` from the index to the files, the first time
    /// it's asked for, without building the project again. Whether anything
    /// was added.
    fn add(&mut self, name: &str) -> bool {
        if !self.tried.insert(name.to_lowercase()) {
            return false;
        }
        let found = self.index.by_name.get(&name.to_lowercase()).cloned();
        let mut loaded = false;
        for (root, path) in found.into_iter().flatten() {
            if let Some(source) = self.classes.source(&path, self.precedences) {
                let origin = Origin {
                    root,
                    package: package_of(&path),
                    path: path.clone(),
                };
                self.files.push((origin, source.table.clone()));
                self.sources.insert(path, (source, OnceCell::new()));
                loaded = true;
            }
        }
        loaded
    }

    /// The document's class, if it has a tree.
    pub(crate) fn current(&self) -> Option<ClassId> {
        let path = &self.current.path;
        (self.project.classes()).find(|&c| self.project.origin(c).path == *path)
    }

    /// The document's class, with its chain of parents loaded.
    pub(crate) fn current_chain(&mut self) -> Option<ClassId> {
        let path = self.current.path.clone();
        self.complete(|p| p.classes().find(|&c| p.origin(c).path == path))
    }

    /// The class `name`, loaded with its chain of parents, as far as the
    /// index has them.
    pub(crate) fn class(&mut self, name: &str) -> Option<ClassId> {
        self.load(name);
        self.complete(|project| project.class(name))
    }

    /// Loads the parents of the class `find` gives that are missing, and
    /// gives it again, in the project as it is then.
    fn complete(&mut self, find: impl Fn(&Project) -> Option<ClassId>) -> Option<ClassId> {
        loop {
            let class = find(&self.project)?;
            let last = self.project.chain(class).last()?;
            match self.project.parent(last).clone() {
                Parent::Missing(name) if self.load(&name) => continue,
                _ => return find(&self.project),
            }
        }
    }

    /// The type of `operand` in `scope` of the document's class, with the
    /// classes it goes through loaded: each class, and the class a struct or
    /// enum is named with (`Class.Struct`).
    pub(crate) fn typed(
        &mut self,
        scope: usagi_core::symbols::ScopeId,
        operand: &Operand,
    ) -> Option<Typed> {
        if let Operand::Member(inner, _) | Operand::Index(inner) | Operand::Call(inner, _) = operand
        {
            if let Some(inner) = self.typed(scope, inner) {
                self.load_type(&inner);
            }
        }
        type_of(&self.project, self.current()?, scope, operand)
    }

    /// Loads the class `typed` names, or the class a struct or enum it
    /// names is declared in, with their parents.
    pub(crate) fn load_type(&mut self, typed: &Typed) {
        if let Some(name) = class_name(&typed.type_) {
            let owner = name.split('.').next().unwrap_or(name).to_string();
            self.class(&owner);
        }
    }

    /// The member `name` in `namespace` of what `typed` is: a class's, or a
    /// struct's field.
    fn member_of(&self, typed: &Typed, namespace: Namespace, name: &str) -> Option<Declaration> {
        let type_name = class_name(&typed.type_)?;
        if let Some(class) = self.project.class_from(typed.class, type_name) {
            return self.project.lookup(class, namespace, name).found();
        }
        // A struct (`Struct` or `Class.Struct`), as `typing` finds its
        // members: in the struct's own scope.
        let struct_ = self.project.resolve_type(typed.class, type_name).found()?;
        let table = self.project.table(struct_.class);
        let (scope, _) =
            (table.scopes()).find(|(_, scope)| scope.kind == ScopeKind::Struct(struct_.symbol))?;
        let name = usagi_core::ast::Identifier::new(name);
        let symbol = *table
            .scope(scope)
            .declarations(Namespace::Value, &name)
            .first()?;
        Some(Declaration {
            class: struct_.class,
            symbol,
        })
    }

    fn resolve(&mut self, target: &Target) -> Option<Found> {
        let declaration = match target {
            Target::Class(name) => return self.class_found(name),
            Target::Type { class, name } => {
                let class = self.class(class)?;
                self.project.lookup(class, Namespace::Type, name).found()?
            }
            // Or else a class: `super(TeamGame)`, a cast (`Pawn(Other)`).
            Target::Use(used) => match self.use_declaration(used) {
                Some(found) => found,
                None => return self.class_found(&used.name),
            },
            Target::Default(member) => return self.default_member(member),
            Target::Member(member) => {
                let namespace = match (&member.of, member.kind) {
                    (MemberOf::Default(_), _) => Namespace::Value,
                    (MemberOf::Static(_) | MemberOf::Super(_), _) | (_, ReferenceKind::Call) => {
                        Namespace::Function
                    }
                    _ => Namespace::Value,
                };
                let class = match &member.of {
                    MemberOf::Object(operand)
                    | MemberOf::Static(operand)
                    | MemberOf::Default(operand) => {
                        // The document's own chain first, for the names the
                        // operand uses; then what its type names, and its
                        // type again, in the project as it is then.
                        self.current_chain()?;
                        let typed = self.typed(member.scope, operand)?;
                        self.load_type(&typed);
                        let typed = self.typed(member.scope, operand)?;
                        let found = self.member_of(&typed, namespace, &member.name)?;
                        return self.found(found);
                    }
                    MemberOf::Super(None) => {
                        let current = self.current_chain()?;
                        match self.project.parent(current) {
                            Parent::Class(parent) => *parent,
                            _ => return None,
                        }
                    }
                    MemberOf::Super(Some(name)) => self.class(name)?,
                };
                self.project
                    .lookup(class, namespace, &member.name)
                    .found()?
            }
        };
        self.found(declaration)
    }

    /// The declaration a name the document uses but doesn't declare refers
    /// to: in the class's chain (a state's own functions first), or a
    /// value of another class's enum.
    /// A struct's member, or an object's property, that `defaultproperties`
    /// assigns: found through the types of the values it's inside.
    fn default_member(&mut self, member: &usagi_core::symbols::DefaultMember) -> Option<Found> {
        use usagi_core::symbols::ScopeId;
        let class = match &member.class {
            Some(name) => self.class(name)?,
            None => self.current_chain()?,
        };
        if member.path.is_empty() {
            let found = self.project.lookup(class, Namespace::Value, &member.name);
            return self.found(found.found()?);
        }
        // Each value's type, with the classes it names loaded, down to the
        // struct the name is a member of.
        let mut typed = None;
        for steps in 1..=member.path.len() {
            let operand = member.operand(steps)?;
            let found = type_of(&self.project, class, ScopeId::CLASS, &operand)?;
            self.load_type(&found);
            typed = type_of(&self.project, class, ScopeId::CLASS, &operand);
        }
        let declaration = self.member_of(&typed?, Namespace::Value, &member.name)?;
        self.found(declaration)
    }

    fn use_declaration(&mut self, used: &UnresolvedUse) -> Option<Declaration> {
        let current = self.current_chain()?;
        let state = self.state_of(current, used.scope);
        let found = used.namespaces.iter().find_map(|&namespace| {
            match (&state, namespace) {
                (Some(state), Namespace::Function) => self
                    .project
                    .lookup_function_in_state(current, state, &used.name),
                _ => self.project.lookup(current, namespace, &used.name),
            }
            .found()
        });
        let value = used.namespaces.contains(&Namespace::Value);
        found.or_else(|| {
            value
                .then(|| self.foreign_enum_value(current, &used.name))
                .flatten()
        })
    }

    /// A value of an enum another class declares, which UCC finds through
    /// the type the value is expected to have (`Hint->Enum` in
    /// `FScriptCompiler::GetToken`, `Editor/Src/UnScrCom.cpp`): the other
    /// side of a comparison or assignment, or a `switch`'s subject. The
    /// file's table doesn't record those, but a class can only expect a
    /// type it declares something with, so the enums looked in are those
    /// of the classes the document's declarations name as types (`var
    /// Gun G`, `local DarkestHourGame.ArtilleryResponse R`).
    fn foreign_enum_value(&mut self, current: ClassId, name: &str) -> Option<Declaration> {
        if self.enum_values.is_none() {
            self.load_declared_types(current);
            let mut values = HashMap::new();
            for class in self.project.classes() {
                for (symbol, declared) in self.project.table(class).iter() {
                    if matches!(declared.kind, SymbolKind::EnumValue { .. }) {
                        let found = Declaration { class, symbol };
                        values.entry(declared.name.to_lowercase()).or_insert(found);
                    }
                }
            }
            self.enum_values = Some(values);
        }
        self.enum_values
            .as_ref()?
            .get(&name.to_lowercase())
            .copied()
    }

    /// Loads the classes the document's declarations name as types, all at
    /// once: the project is built again once.
    fn load_declared_types(&mut self, current: ClassId) {
        let mut owners: Vec<String> = Vec::new();
        for symbol in self.project.table(current).symbols() {
            let type_ = match &symbol.kind {
                SymbolKind::Function { return_type, .. } => return_type.as_ref(),
                kind => kind.type_(),
            };
            if let Some(type_name) = type_.and_then(class_name) {
                let owner = type_name
                    .split('.')
                    .next()
                    .unwrap_or(type_name)
                    .to_lowercase();
                if !owners.contains(&owner) {
                    owners.push(owner);
                }
            }
        }
        let mut added = false;
        for owner in &owners {
            added |= self.add(owner);
        }
        if added {
            self.rebuild();
        }
    }

    /// The state whose code `scope` is in, if it's in one.
    fn state_of(&self, class: ClassId, scope: usagi_core::symbols::ScopeId) -> Option<String> {
        let table = self.project.table(class);
        let mut next = Some(scope);
        while let Some(id) = next {
            let scope = table.scope(id);
            if let ScopeKind::State(symbol) = scope.kind {
                return Some(table.symbol(symbol).name.to_string());
            }
            next = scope.parent;
        }
        None
    }

    /// The text, tokens and comments of the file `path`: the document's
    /// tree's, or a loaded class's.
    pub(crate) fn text(&self, path: &Path) -> Option<(&str, &[Token], &[Range<usize>])> {
        if *path == self.current.path {
            let (_, comments, text) = self.current.tree?;
            let tokens = self
                .current_tokens
                .get_or_init(|| usagi_core::lexer::lex(text));
            return Some((text, tokens, comments));
        }
        let (source, tokens) = self.sources.get(path)?;
        let text = &source.document.text;
        let tokens = tokens.get_or_init(|| usagi_core::lexer::lex(text));
        Some((text, tokens, &source.comments))
    }

    fn place(&self, path: &Path, span: Range<usize>) -> Place {
        match self.sources.get(path) {
            Some((source, _)) if *path != self.current.path => {
                Place::File(path.to_path_buf(), source.clone(), span)
            }
            _ => Place::Current(span),
        }
    }

    fn found(&self, declaration: Declaration) -> Option<Found> {
        let symbol = self.project.symbol(declaration);
        let owner = self.project.name(declaration.class);
        let path = &self.project.origin(declaration.class).path;
        let (text, tokens, comments) = self.text(path)?;
        let span = symbol.span.start..symbol.span.end.max(symbol.span.start);
        let signature = matches!(symbol.kind, SymbolKind::Function { .. }).then(|| {
            crate::signature::label(&crate::navigation::declaration_line(
                text, tokens, span.start,
            ))
        });
        Some(Found {
            signature,
            markdown: describe(
                text,
                tokens,
                comments,
                span.start,
                &symbol.kind,
                Some(owner),
            ),
            place: self.place(path, span),
        })
    }

    /// A class, found by name: its declaration.
    fn class_found(&mut self, name: &str) -> Option<Found> {
        let class = self.class(name)?;
        let info = self.project.table(class).class()?;
        let path = self.project.origin(class).path.clone();
        let (text, tokens, comments) = self.text(&path)?;
        let span = info.span.start..info.span.end.max(info.span.start);
        Some(Found {
            signature: None,
            markdown: crate::navigation::describe_line(text, tokens, comments, span.start, "class"),
            place: self.place(&path, span),
        })
    }
}

#[cfg(test)]
mod tests;
