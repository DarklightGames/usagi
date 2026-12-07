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

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use usagi_core::ProgramResult;
use usagi_core::operators::Precedences;
use usagi_core::project::{ClassId, Declaration, Lookup, Origin, Parent, Project};
use usagi_core::symbols::{MemberOf, MemberUse, Namespace, ReferenceKind, ScopeKind, SymbolTable};
use usagi_core::symbols::{Operand, TypeRef, UnresolvedUse};
use usagi_core::typing::type_of;
use usagi_runtime::game::find_ci;

use crossbeam_channel::{Receiver, Sender};
use lsp_server::{Message, Response};
use lsp_types::{Hover, HoverContents, Location, MarkupContent, MarkupKind};

use crate::document::Document;
use crate::navigation::describe;
use crate::worker::{Resolve, Want};

/// What the lookups thread is asked, with the game's source roots (the
/// mod's first) and how its operators group.
pub enum Ask {
    /// Hover or go-to-definition, answered to the editor.
    Resolve {
        job: Box<Resolve>,
        roots: Vec<PathBuf>,
        precedences: Precedences,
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
pub fn spawn(asked: Receiver<Ask>, client: Sender<Message>) -> std::thread::JoinHandle<()> {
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

/// The document the lookup is for: its path, and its last tree and the text
/// it was parsed from, if it has one.
pub struct Current<'a> {
    pub path: PathBuf,
    pub tree: Option<(&'a ProgramResult, &'a str)>,
}

/// Where a declaration is: in the document's last tree, or in a class's
/// source (with its document, for positions).
pub enum Place {
    Current(Range<usize>),
    File(PathBuf, Arc<Source>, Range<usize>),
}

pub struct Found {
    pub place: Place,
    /// What it is, as Markdown.
    pub markdown: String,
}

/// The class files under some source roots, by class name in lowercase,
/// with the index of their root.
struct Index {
    watched: Vec<(PathBuf, Option<SystemTime>)>,
    by_name: HashMap<String, Vec<(usize, PathBuf)>>,
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

impl Index {
    fn new(roots: &[PathBuf]) -> Index {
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

    fn is_current(&self) -> bool {
        self.watched
            .iter()
            .all(|(path, time)| modified(path) == *time)
    }
}

/// The package a class file is in: the folder above its `Classes` folder.
fn package_of(path: &Path) -> Option<String> {
    let package = path.parent()?.parent()?;
    Some(package.file_name()?.to_string_lossy().into_owned())
}

/// What the worker keeps between lookups.
#[derive(Default)]
pub struct Classes {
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
            tree: (job.tree.as_ref()).map(|(tree, text)| (&**tree, &**text)),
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
        };
        if let Some((tree, _)) = current.tree {
            let root = roots
                .iter()
                .position(|r| current.path.starts_with(r))
                .unwrap_or(0);
            let origin = Origin {
                root,
                package: package_of(&current.path),
                path: current.path.clone(),
            };
            if let Some(class) = tree.symbols.class() {
                // The file is the class: the one on disk is older.
                session.tried.insert(class.name.to_lowercase());
            }
            session.files.push((origin, tree.symbols.clone()));
            session.rebuild();
        }
        session.resolve(target)
    }
}

struct Session<'a> {
    classes: &'a mut Classes,
    index: Arc<Index>,
    precedences: &'a Precedences,
    current: &'a Current<'a>,
    files: Vec<(Origin, SymbolTable)>,
    sources: HashMap<PathBuf, Arc<Source>>,
    /// The classes looked for in the index, in lowercase.
    tried: HashSet<String>,
    project: Project,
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
    /// for. Whether anything was loaded.
    fn load(&mut self, name: &str) -> bool {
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
                self.sources.insert(path, source);
                loaded = true;
            }
        }
        if loaded {
            self.rebuild();
        }
        loaded
    }

    /// The document's class, if it has a tree.
    fn current(&self) -> Option<ClassId> {
        let path = &self.current.path;
        (self.project.classes()).find(|&c| self.project.origin(c).path == *path)
    }

    /// The document's class, with its chain of parents loaded.
    fn current_chain(&mut self) -> Option<ClassId> {
        let path = self.current.path.clone();
        self.complete(|p| p.classes().find(|&c| p.origin(c).path == path))
    }

    /// The class `name`, loaded with its chain of parents, as far as the
    /// index has them.
    fn class(&mut self, name: &str) -> Option<ClassId> {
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
    /// classes it goes through loaded.
    fn class_of(
        &mut self,
        scope: usagi_core::symbols::ScopeId,
        operand: &Operand,
    ) -> Option<(ClassId, String)> {
        if let Operand::Member(inner, _) | Operand::Index(inner) | Operand::Call(inner) = operand {
            self.class_of(scope, inner);
        }
        let current = self.current()?;
        let typed = type_of(&self.project, current, scope, operand)?;
        let name = class_name(&typed.type_)?.to_string();
        let class = self.class(&name)?;
        Some((class, name))
    }

    fn resolve(&mut self, target: &Target) -> Option<Found> {
        let declaration = match target {
            Target::Class(name) => return self.class_found(name),
            Target::Type { class, name } => {
                let class = self.class(class)?;
                self.project.lookup(class, Namespace::Type, name).found()?
            }
            Target::Use(used) => {
                let current = self.current_chain()?;
                let state = self.state_of(current, used.scope);
                used.namespaces.iter().find_map(|&namespace| {
                    match (&state, namespace) {
                        (Some(state), Namespace::Function) => self
                            .project
                            .lookup_function_in_state(current, state, &used.name),
                        _ => self.project.lookup(current, namespace, &used.name),
                    }
                    .found()
                })?
            }
            Target::Member(member) => {
                let namespace = match (&member.of, member.kind) {
                    (MemberOf::Default(_), _) => Namespace::Value,
                    (MemberOf::Static(_) | MemberOf::Super(_), _) | (_, ReferenceKind::Call) => {
                        Namespace::Function
                    }
                    _ => Namespace::Value,
                };
                let class = match &member.of {
                    MemberOf::Super(None) => {
                        let current = self.current_chain()?;
                        match self.project.parent(current) {
                            Parent::Class(parent) => *parent,
                            _ => return None,
                        }
                    }
                    MemberOf::Super(Some(name)) => self.class(name)?,
                    MemberOf::Object(operand)
                    | MemberOf::Static(operand)
                    | MemberOf::Default(operand) => {
                        // The document's own chain first, for the names the
                        // operand uses.
                        self.current_chain()?;
                        let (_, name) = self.class_of(member.scope, operand)?;
                        self.project.class(&name)?
                    }
                };
                match self.project.lookup(class, namespace, &member.name) {
                    Lookup::Found(declaration) => declaration,
                    _ => return None,
                }
            }
        };
        self.found(declaration)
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

    /// The text and comments of the file `path`: the document's tree's, or
    /// a loaded class's.
    fn text(&self, path: &Path) -> Option<(&str, &[Range<usize>])> {
        if *path == self.current.path {
            let (tree, text) = self.current.tree?;
            return Some((text, &tree.comments));
        }
        let source = self.sources.get(path)?;
        Some((&source.document.text, &source.comments))
    }

    fn place(&self, path: &Path, span: Range<usize>) -> Place {
        match self.sources.get(path) {
            Some(source) if *path != self.current.path => {
                Place::File(path.to_path_buf(), source.clone(), span)
            }
            _ => Place::Current(span),
        }
    }

    fn found(&self, declaration: Declaration) -> Option<Found> {
        let symbol = self.project.symbol(declaration);
        let owner = self.project.name(declaration.class);
        let path = &self.project.origin(declaration.class).path;
        let (text, comments) = self.text(path)?;
        let span = symbol.span.start..symbol.span.end.max(symbol.span.start);
        Some(Found {
            markdown: describe(text, comments, span.start, &symbol.kind, Some(owner)),
            place: self.place(path, span),
        })
    }

    /// A class, found by name: its declaration.
    fn class_found(&mut self, name: &str) -> Option<Found> {
        let class = self.class(name)?;
        let info = self.project.table(class).class()?;
        let path = self.project.origin(class).path.clone();
        let (text, comments) = self.text(&path)?;
        let span = info.span.start..info.span.end.max(info.span.start);
        Some(Found {
            markdown: crate::navigation::describe_line(text, comments, span.start, "class"),
            place: self.place(&path, span),
        })
    }
}

#[cfg(test)]
mod tests;
