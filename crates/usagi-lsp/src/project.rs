//! The lints that look at other classes (`usagi_core::project_lint`), run on
//! a document after each parse against an index of every class in the
//! game's source, kept in memory on a thread of its own.
//!
//! - **The index** is every class file under the source roots (the mod's
//!   first), each parsed for its symbol table, in parallel, the first time.
//!   Before each run, the files are checked: one that changed on disk is
//!   parsed again, and the folders are listed again when they change.
//! - **The document's own table** replaces its file's in the index
//!   (`Project::replace_table`), so that its problems are those of the text
//!   in the editor. The project is built again only when files changed, or
//!   when the document's class or parent did.
//! - **Only the lints enabled** for the document run, so that a lint that
//!   looks at the whole project (R020, R021) costs nothing unless selected.
//! - **C022 checks calls** with the names of the classes in the game's
//!   compiled packages, read once per game.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crossbeam_channel::{Receiver, Sender};
use lsp_types::Uri;
use usagi_core::operators::Precedences;
use usagi_core::project::{ClassId, Origin, Project};
use usagi_core::project_lint::{self, Context};
use usagi_core::symbols::SymbolTable;
use usagi_core::{Lint, ProgramError};

use crate::classes::{Index, modified, package_of};
use crate::worker::Done;

/// A document to run the project lints on.
pub struct Request {
    pub uri: Uri,
    pub version: i32,
    pub path: PathBuf,
    /// The text that was parsed, and its table.
    pub text: String,
    pub table: SymbolTable,
    /// The game's source roots, the mod's first.
    pub roots: Vec<PathBuf>,
    pub precedences: Precedences,
    /// Where the game's compiled packages are found from
    /// (`Settings::game_dir`).
    pub game_dir: PathBuf,
    /// The project lints enabled for the document.
    pub lints: Vec<Lint>,
}

/// A document's problems from the project lints, in a version of its text.
pub struct Linted {
    pub uri: Uri,
    pub version: i32,
    pub problems: Vec<ProgramError>,
}

/// Starts the thread, with the parser's large stack. It runs until
/// `asked` is closed.
pub fn spawn(asked: Receiver<Request>, done: Sender<Done>) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("usagi-lsp-project".to_string())
        .stack_size(usagi_core::STACK_SIZE)
        .spawn(move || {
            let mut projects = Projects::default();
            while let Ok(request) = asked.recv() {
                // Of the requests waiting, only each document's latest counts.
                let mut batch: Vec<Request> =
                    std::iter::once(request).chain(asked.try_iter()).collect();
                let mut seen = HashSet::new();
                batch.reverse();
                batch.retain(|r| seen.insert(r.uri.clone()));
                batch.reverse();
                for request in batch {
                    let _ = done.send(Done::Linted(projects.lint(request)));
                }
            }
        })
        .expect("the project thread starts")
}

/// A file's table, and the time it was modified when it was parsed.
struct Parsed {
    time: Option<SystemTime>,
    table: Option<SymbolTable>,
}

/// The index of one game's source.
struct Indexed {
    index: Index,
    files: HashMap<PathBuf, Parsed>,
    /// The project of `files`, and each file's class in it, once built.
    project: Option<(Project, HashMap<PathBuf, ClassId>)>,
}

#[derive(Default)]
pub struct Projects {
    /// By the source roots.
    indexed: HashMap<Vec<PathBuf>, Indexed>,
    /// The classes the compiled packages of each game declare, by its
    /// folder, in lowercase; `None` if the game can't be found.
    compiled: HashMap<PathBuf, Option<HashSet<String>>>,
}

impl Projects {
    /// The problems the lints `request` asks for find in its document.
    pub fn lint(&mut self, request: Request) -> Linted {
        let problems = self.problems(&request).unwrap_or_default();
        Linted {
            uri: request.uri,
            version: request.version,
            problems,
        }
    }

    fn problems(&mut self, request: &Request) -> Option<Vec<ProgramError>> {
        let compiled = (self.compiled.entry(request.game_dir.clone()))
            .or_insert_with(|| compiled_classes(&request.game_dir));
        let indexed = (self.indexed.entry(request.roots.clone()))
            .or_insert_with(|| Indexed::new(&request.roots));
        indexed.refresh(&request.roots, &request.precedences);
        let (project, class) = indexed.project_with(&request.path, request.table.clone())?;
        let is_compiled = |name: &str| {
            compiled
                .as_ref()
                .is_some_and(|names| names.contains(&name.to_lowercase()))
        };
        let library = usagi_runtime::NoLibrary;
        let mut context = Context::new(project, &library);
        if compiled.is_some() {
            context = context.with_compiled(&is_compiled);
        }
        let enabled = |lint| request.lints.contains(&lint);
        Some(project_lint::lint_selected(
            &context,
            class,
            &request.text,
            &enabled,
        ))
    }
}

/// The names of the classes the compiled packages of the game at `dir`
/// declare, if it's a game.
fn compiled_classes(dir: &Path) -> Option<HashSet<String>> {
    let game = usagi_runtime::Game::find(dir)?;
    let packages = usagi_pkg::Packages::new(game.paths);
    Some(usagi_runtime::class_names(&packages))
}

impl Indexed {
    fn new(roots: &[PathBuf]) -> Indexed {
        Indexed {
            index: Index::new(roots),
            files: HashMap::new(),
            project: None,
        }
    }

    /// Lists the folders again if they changed, and parses the files that
    /// changed since they were parsed. The project is built again if any
    /// did.
    fn refresh(&mut self, roots: &[PathBuf], precedences: &Precedences) {
        if !self.index.is_current() {
            self.index = Index::new(roots);
        }
        let listed: HashSet<&PathBuf> = self.index.files().map(|(_, path)| path).collect();
        let before = self.files.len();
        self.files.retain(|path, _| listed.contains(path));
        let mut changed = self.files.len() != before;
        let stale: Vec<(PathBuf, Option<SystemTime>)> = (listed.into_iter())
            .map(|path| (path.clone(), modified(path)))
            .filter(|(path, time)| self.files.get(path).is_none_or(|p| p.time != *time))
            .collect();
        changed |= !stale.is_empty();
        for (path, parsed) in parse_all(stale, precedences) {
            self.files.insert(path, parsed);
        }
        if changed {
            self.project = None;
        }
    }

    /// The project, with `table` as the class at `path`, and the class.
    fn project_with(&mut self, path: &Path, table: SymbolTable) -> Option<(&Project, ClassId)> {
        let table = match &mut self.project {
            Some((project, classes)) => match classes.get(path) {
                Some(&class) => match project.replace_table(class, table) {
                    Ok(()) => {
                        let (project, _) = self.project.as_ref()?;
                        return Some((project, class));
                    }
                    Err(table) => table,
                },
                None => table,
            },
            None => table,
        };
        self.build(path, table);
        let (project, classes) = self.project.as_ref()?;
        Some((project, *classes.get(path)?))
    }

    /// Builds the project of the files, with `table` as the one at `path`.
    fn build(&mut self, path: &Path, table: SymbolTable) {
        let roots = (self.index.files()).map(|(root, file)| (file.clone(), root));
        let mut roots: HashMap<PathBuf, usize> = roots.collect();
        roots.entry(path.to_path_buf()).or_insert(0);
        let mut current = Some(table);
        let files: Vec<(Origin, SymbolTable)> = (roots.into_iter())
            .filter_map(|(file, root)| {
                let table = if file == path {
                    current.take()?
                } else {
                    self.files.get(&file)?.table.clone()?
                };
                let origin = Origin {
                    root,
                    package: package_of(&file),
                    path: file,
                };
                Some((origin, table))
            })
            .collect();
        let project = Project::build(files);
        let classes = (project.classes())
            .map(|class| (project.origin(class).path.clone(), class))
            .collect();
        self.project = Some((project, classes));
    }
}

/// Parses `files`, on as many threads as there are cores, each with the
/// parser's large stack.
fn parse_all(
    files: Vec<(PathBuf, Option<SystemTime>)>,
    precedences: &Precedences,
) -> Vec<(PathBuf, Parsed)> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let size = files.len().div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        let handles: Vec<_> = (files.chunks(size))
            .map(|chunk| {
                std::thread::Builder::new()
                    .stack_size(usagi_core::STACK_SIZE)
                    .spawn_scoped(scope, move || {
                        (chunk.iter())
                            .map(|(path, time)| {
                                let parsed = Parsed {
                                    time: *time,
                                    table: parse(path, precedences),
                                };
                                (path.clone(), parsed)
                            })
                            .collect::<Vec<_>>()
                    })
                    .expect("a parsing thread starts")
            })
            .collect();
        (handles.into_iter())
            .flat_map(|handle| handle.join().unwrap_or_default())
            .collect()
    })
}

/// The table of the class file at `path`, if it can be read and parses.
fn parse(path: &Path, precedences: &Precedences) -> Option<SymbolTable> {
    let text = usagi_core::source::decode(&std::fs::read(path).ok()?);
    let options = usagi_core::ParseOptions::default();
    let parsed = std::panic::catch_unwind(|| {
        usagi_core::parse_program_with_precedences(&text, &options, precedences)
    });
    Some(parsed.ok()?.ok()?.symbols)
}
