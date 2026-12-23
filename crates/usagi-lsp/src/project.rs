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
//!   compiled packages, and S025 and C026 object references with their
//!   objects. The packages are read again when they change
//!   (`compiled.rs`), and then the main loop has every open document
//!   linted again.

use std::collections::{HashMap, HashSet};
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use lsp_server::{Message, RequestId, Response};
use lsp_types::{InlayHint, InlayHintKind, InlayHintLabel, Uri};
use usagi_core::operators::Precedences;
use usagi_core::project::{ClassId, Origin, Project};
use usagi_core::project_lint::{self, Context};
use usagi_core::symbols::SymbolTable;
use usagi_core::{Lint, ProgramError};

use crate::classes::{Index, modified, package_of};
use crate::compiled::{Compiled, POLL};
use crate::document::Document;
use crate::edits::Edits;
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

/// What the thread is asked.
pub enum Ask {
    /// Run the project lints on a document: answered to the main loop.
    Lint(Box<Request>),
    /// Inlay hints for a document: answered to the editor.
    Hints(Box<Hints>),
    /// A rename: answered to the editor.
    Rename(Box<Rename>),
    /// The document at a path was closed: the project has its file's table
    /// again, not the document's.
    Closed {
        path: PathBuf,
        precedences: Precedences,
    },
}

/// Inlay hints for a range of a document: arguments' names at calls.
pub struct Hints {
    pub id: RequestId,
    /// The document's file, if it's one.
    pub path: Option<PathBuf>,
    /// Its last tree's table, and the edits since.
    pub table: SymbolTable,
    pub edits: Edits,
    /// Its text as it is now, and the range asked for.
    pub text: String,
    pub range: lsp_types::Range,
    pub roots: Vec<PathBuf>,
    pub precedences: Precedences,
}

/// A rename of a class member, or the check that there's one to make
/// (`prepareRename`, when `new_name` is `None`).
pub struct Rename {
    pub id: RequestId,
    pub uri: Uri,
    /// The document's file, if it's one.
    pub path: Option<PathBuf>,
    /// The text of its last tree, which is the text as it is, and its table.
    pub text: String,
    pub table: SymbolTable,
    pub offset: usize,
    pub new_name: Option<String>,
    /// Whether the editor can rename a file in the edit, as renaming a class
    /// needs.
    pub rename_files: bool,
    /// The other documents the editor has open, with their text.
    pub open: Vec<(PathBuf, String)>,
    /// The workspace's folders: a rename never changes a file outside them.
    pub workspace: Vec<PathBuf>,
    pub roots: Vec<PathBuf>,
    pub precedences: Precedences,
}

/// A document's problems from the project lints, in a version of its text.
pub struct Linted {
    pub uri: Uri,
    pub version: i32,
    pub problems: Vec<ProgramError>,
}

/// Starts the thread, with the parser's large stack. It runs until
/// `asked` is closed.
pub fn spawn(
    asked: Receiver<Ask>,
    client: Sender<Message>,
    done: Sender<Done>,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("usagi-lsp-project".to_string())
        .stack_size(usagi_core::STACK_SIZE)
        .spawn(move || {
            let mut projects = Projects::default();
            let mut check = Instant::now() + POLL;
            loop {
                if Instant::now() >= check {
                    if projects.compiled.poll() {
                        let _ = done.send(Done::PackagesChanged);
                    }
                    check = Instant::now() + POLL;
                }
                let ask = match asked.recv_deadline(check) {
                    Ok(ask) => ask,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => break,
                };
                // Of the runs waiting, only each document's latest counts.
                let mut batch: Vec<Ask> = std::iter::once(ask).chain(asked.try_iter()).collect();
                let mut seen = HashSet::new();
                batch.reverse();
                batch.retain(|ask| match ask {
                    Ask::Lint(request) => seen.insert(request.uri.clone()),
                    Ask::Hints(_) | Ask::Rename(_) | Ask::Closed { .. } => true,
                });
                batch.reverse();
                for ask in batch {
                    if !matches!(ask, Ask::Rename(_)) {
                        projects.forget_rename();
                    }
                    match ask {
                        Ask::Lint(request) => {
                            let _ = done.send(Done::Linted(projects.lint(*request)));
                        }
                        Ask::Hints(hints) => {
                            let id = hints.id.clone();
                            let found = projects.hints(*hints);
                            let _ = client.send(Response::new_ok(id, found).into());
                        }
                        Ask::Rename(rename) => {
                            let id = rename.id.clone();
                            let response = match projects.rename(*rename) {
                                Ok(value) => Response::new_ok(id, value),
                                Err(message) => Response::new_err(
                                    id,
                                    lsp_server::ErrorCode::RequestFailed as i32,
                                    message,
                                ),
                            };
                            let _ = client.send(response.into());
                        }
                        Ask::Closed { path, precedences } => {
                            for indexed in projects.indexed.values_mut() {
                                indexed.closed(&path, &precedences);
                            }
                        }
                    }
                }
            }
        })
        .expect("the project thread starts")
}

/// A file's table, and the time it was modified when it was parsed.
struct Parsed {
    time: Option<SystemTime>,
    table: Table,
}

/// Where a file's table is. A game's tables take hundreds of megabytes, so
/// each is held once: here until the project is built, then by the project,
/// which gives them back when it's built again. A file's table is trimmed
/// (`SymbolTable::trim`), as the lints read only the linted class's in
/// full; an open document's, from the worker, isn't.
enum Table {
    /// The file can't be read, or doesn't parse.
    Unparsed,
    Here(SymbolTable),
    InProject,
}

impl Table {
    fn parsed(table: Option<SymbolTable>) -> Table {
        table.map_or(Table::Unparsed, Table::Here)
    }
}

/// The index of one game's source.
struct Indexed {
    index: Index,
    files: HashMap<PathBuf, Parsed>,
    /// The project of `files`, and each file's class in it, once built.
    project: Option<(Project, HashMap<PathBuf, ClassId>)>,
    /// The files whose table in the project is an open document's, from its
    /// text rather than the file's (which may not exist yet). Another
    /// document's lints see it until the document is closed, or its file
    /// changes.
    open: HashSet<PathBuf>,
}

#[derive(Default)]
pub struct Projects {
    /// By the source roots.
    indexed: HashMap<Vec<PathBuf>, Indexed>,
    /// Each game's compiled packages.
    compiled: Compiled,
    /// The project of full tables a rename's check built, for the rename
    /// that follows it.
    renaming: Option<Renaming>,
}

/// A project of full tables, kept from a rename's check for the rename:
/// for the document at `path`, with `text`, under `roots`.
struct Renaming {
    roots: Vec<PathBuf>,
    path: PathBuf,
    text: String,
    project: Project,
    class: ClassId,
}

/// Gives the memory freed back to the system. glibc keeps what's freed for
/// the thread that allocated it, and a rename's project of full tables,
/// parsed on every core, is hundreds of megabytes: without this the process
/// stays that large.
fn release_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> std::ffi::c_int;
        }
        // SAFETY: it only gives back memory that's free.
        unsafe {
            malloc_trim(0);
        }
    }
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

    /// The names of the arguments of the functions called in `hints`'s
    /// range, before each argument that isn't a name the same. A call of one
    /// argument has none.
    pub fn hints(&mut self, hints: Hints) -> Vec<InlayHint> {
        let path = hints
            .path
            .clone()
            .unwrap_or_else(|| PathBuf::from("Untitled.uc"));
        let single;
        let (project, class) = if hints.roots.is_empty() {
            let origin = Origin {
                root: 0,
                package: None,
                path,
            };
            single = Project::build(vec![(origin, hints.table)]);
            let class = (single.classes().next()).expect("a tree declares a class");
            (&single, class)
        } else {
            let indexed = (self.indexed.entry(hints.roots.clone()))
                .or_insert_with(|| Indexed::new(&hints.roots));
            indexed.refresh(&hints.roots, &hints.precedences);
            // None if another file of the package declares the class too,
            // and is kept in its place.
            match indexed.project_with(&path, hints.table) {
                Some(found) => found,
                None => return Vec::new(),
            }
        };
        let document = Document::new(hints.text, 0);
        let range = document.offset(hints.range.start)..document.offset(hints.range.end);
        let mut found = Vec::new();
        for call in project.table(class).calls() {
            if call.arguments.len() < 2 {
                continue;
            }
            let Some(function) =
                project_lint::called_function(project, class, call.scope, &call.callee)
            else {
                continue;
            };
            let names = project_lint::argument_names(project, function);
            for (argument, name) in call.arguments.iter().zip(names) {
                let Some((span, given)) = argument else {
                    continue;
                };
                if given
                    .as_ref()
                    .is_some_and(|g| g.as_str().eq_ignore_ascii_case(name))
                {
                    continue;
                }
                let Some(span) = hints.edits.forward_span(span.start..span.end) else {
                    continue;
                };
                if span.start < range.start || span.start > range.end {
                    continue;
                }
                found.push(InlayHint {
                    position: document.position(span.start),
                    label: InlayHintLabel::String(format!("{name}:")),
                    kind: Some(InlayHintKind::PARAMETER),
                    text_edits: None,
                    tooltip: None,
                    padding_left: None,
                    padding_right: Some(true),
                    data: None,
                });
            }
        }
        found
    }

    /// The answer to a rename: the name's range and text for a check, the
    /// edit of every file for a rename, or why not. A check's project is
    /// kept for the rename that follows it.
    fn rename(&mut self, rename: Rename) -> Result<serde_json::Value, String> {
        let path = rename.path.clone().ok_or("only a file can be renamed in")?;
        if rename.roots.is_empty() {
            let origin = Origin {
                root: 0,
                package: None,
                path: path.clone(),
            };
            let project = Project::build(vec![(origin, rename.table.clone())]);
            let class = (project.classes().next()).ok_or("the file declares no class")?;
            return answer_rename(&project, class, None, &path, rename);
        }
        let indexed = (self.indexed.entry(rename.roots.clone()))
            .or_insert_with(|| Indexed::new(&rename.roots));
        let changed = indexed.refresh(&rename.roots, &rename.precedences);
        let failed = (indexed.files.iter())
            .filter(|(file, parsed)| matches!(parsed.table, Table::Unparsed) && **file != path)
            .map(|(file, _)| file.clone())
            .min();
        let kept = self.renaming.take().filter(|kept| {
            !changed && kept.roots == rename.roots && kept.path == path && kept.text == rename.text
        });
        let (project, class) = match kept {
            Some(kept) => (kept.project, kept.class),
            None => indexed
                .full_project(&path, rename.table.clone(), &rename.precedences)
                .ok_or("another file declares this class too")?,
        };
        let check = rename.new_name.is_none();
        let (roots, text) = (rename.roots.clone(), rename.text.clone());
        let answer = answer_rename(&project, class, failed, &path, rename);
        if check && answer.is_ok() {
            self.renaming = Some(Renaming {
                roots,
                path,
                text,
                project,
                class,
            });
        } else {
            drop(project);
            release_memory();
        }
        answer
    }

    /// Drops the project kept for a rename, once something else is asked:
    /// the rename was cancelled.
    fn forget_rename(&mut self) {
        if self.renaming.take().is_some() {
            release_memory();
        }
    }
}

/// The answer to a rename, in `project`, a project of full tables, from
/// `class`, the document's. `failed` is a file that doesn't parse, if any.
fn answer_rename(
    project: &Project,
    class: ClassId,
    failed: Option<PathBuf>,
    path: &Path,
    rename: Rename,
) -> Result<serde_json::Value, String> {
    if let Some(file) = failed {
        return Err(format!(
            "{} doesn't parse, so uses in it can't be found: fix it first",
            file.display()
        ));
    }
    let (subject, span) = usagi_core::project_refs::subject_at(project, class, rename.offset)
        .ok_or("there's no name to rename here")?;
    let renaming_class = match subject {
        usagi_core::project_refs::Subject::Class(class) => Some(class),
        _ => None,
    };
    if renaming_class.is_some() && !rename.rename_files {
        return Err(
            "renaming a class renames its file, and the editor can't rename files in an edit"
                .into(),
        );
    }
    let uses = usagi_core::project_refs::uses(project, subject);
    let name = usagi_core::project_refs::subject_name(project, subject);
    usagi_core::project_refs::check_rename(project, subject, name.as_str(), &uses)?;
    let describe = |use_: &usagi_core::project_refs::Use| {
        let file = &project.origin(use_.class).path;
        let text = if *file == path {
            Some(rename.text.clone())
        } else {
            read(file)
        };
        let line = text.map_or(0, |t| {
            t[..use_.span.start.min(t.len())].matches('\n').count() + 1
        });
        format!("{}:{line}", file.display())
    };
    if !uses.uncertain.is_empty() {
        let places: Vec<String> = uses.uncertain.iter().take(3).map(describe).collect();
        return Err(format!(
            "{} can't be told apart from other names ({}{}): it isn't renamed in case it's missed",
            name.as_str(),
            places.join(", "),
            if uses.uncertain.len() > 3 {
                ", ..."
            } else {
                ""
            }
        ));
    }
    // The file is named for its class.
    let class_file = match renaming_class {
        Some(class) => {
            let file = project.origin(class).path.clone();
            let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            if !stem.eq_ignore_ascii_case(name.as_str()) {
                return Err(format!(
                    "{} isn't named for its class `{}`",
                    file.display(),
                    name.as_str()
                ));
            }
            Some(file)
        }
        None => None,
    };
    let files: std::collections::BTreeSet<&PathBuf> = (uses.found.iter())
        .map(|u| &project.origin(u.class).path)
        .collect();
    for file in &files {
        if !rename.workspace.iter().any(|w| file.starts_with(w)) {
            return Err(format!(
                "{} is outside the workspace, and uses `{}`",
                file.display(),
                name.as_str()
            ));
        }
        if let Some((_, text)) = rename.open.iter().find(|(open, _)| open == *file) {
            if read(file).as_deref() != Some(text.as_str()) {
                return Err(format!(
                    "{} has changes that aren't saved: save it first",
                    file.display()
                ));
            }
        }
    }
    let document = Document::new(rename.text.clone(), 0);
    let Some(new_name) = rename.new_name else {
        return Ok(
            serde_json::to_value(lsp_types::PrepareRenameResponse::RangeWithPlaceholder {
                range: document.range(span.clone()),
                placeholder: rename.text[span].to_string(),
            })
            .expect("a response is JSON"),
        );
    };
    crate::navigation::check_name(&new_name)?;
    usagi_core::project_refs::check_rename(project, subject, &new_name, &uses)?;
    let mut changes: HashMap<Uri, Vec<lsp_types::TextEdit>> = HashMap::new();
    for file in files {
        let uri = if *file == path {
            rename.uri.clone()
        } else {
            crate::path_to_uri(file).ok_or("a file has no URI")?
        };
        let text = if *file == path {
            rename.text.clone()
        } else {
            read(file).ok_or_else(|| format!("{} can't be read", file.display()))?
        };
        let document = Document::new(text, 0);
        let edits = (uses.found.iter())
            .filter(|u| project.origin(u.class).path == *file)
            .map(|u| lsp_types::TextEdit::new(document.range(u.span.clone()), new_name.clone()))
            .collect();
        changes.insert(uri, edits);
    }
    let Some(file) = class_file else {
        return Ok(serde_json::to_value(lsp_types::WorkspaceEdit {
            changes: Some(changes),
            ..lsp_types::WorkspaceEdit::default()
        })
        .expect("an edit is JSON"));
    };
    // The text edits first, in the files as they are, then the file.
    use lsp_types::{DocumentChangeOperation, ResourceOp};
    let mut operations: Vec<DocumentChangeOperation> = changes
        .into_iter()
        .map(|(uri, edits)| {
            DocumentChangeOperation::Edit(lsp_types::TextDocumentEdit {
                text_document: lsp_types::OptionalVersionedTextDocumentIdentifier {
                    uri,
                    version: None,
                },
                edits: edits.into_iter().map(lsp_types::OneOf::Left).collect(),
            })
        })
        .collect();
    let extension = file.extension().and_then(|e| e.to_str()).unwrap_or("uc");
    let renamed = file.with_file_name(format!("{new_name}.{extension}"));
    if renamed.exists() {
        return Err(format!("{} already exists", renamed.display()));
    }
    let old_uri = if file == path {
        rename.uri.clone()
    } else {
        crate::path_to_uri(&file).ok_or("a file has no URI")?
    };
    operations.push(DocumentChangeOperation::Op(ResourceOp::Rename(
        lsp_types::RenameFile {
            old_uri,
            new_uri: crate::path_to_uri(&renamed).ok_or("a file has no URI")?,
            options: None,
            annotation_id: None,
        },
    )));
    Ok(serde_json::to_value(lsp_types::WorkspaceEdit {
        document_changes: Some(lsp_types::DocumentChanges::Operations(operations)),
        ..lsp_types::WorkspaceEdit::default()
    })
    .expect("an edit is JSON"))
}

impl Projects {
    fn problems(&mut self, request: &Request) -> Option<Vec<ProgramError>> {
        let indexed = (self.indexed.entry(request.roots.clone()))
            .or_insert_with(|| Indexed::new(&request.roots));
        indexed.refresh(&request.roots, &request.precedences);
        let (project, class) = indexed.project_with(&request.path, request.table.clone())?;
        let enabled = |lint| request.lints.contains(&lint);
        let library = usagi_runtime::NoLibrary;
        // Reading a package panics if it's malformed in a way nothing checks,
        // or was replaced after its tables were read. The project is only
        // read here, so it's as it was.
        let lint = |compiled: Option<&(usagi_pkg::Packages, HashSet<String>)>| {
            panic::catch_unwind(AssertUnwindSafe(|| {
                let context = Context::new(project, &library);
                let Some((packages, names)) = compiled else {
                    return project_lint::lint_selected(&context, class, &request.text, &enabled);
                };
                let is_compiled = |name: &str| names.contains(&name.to_lowercase());
                let objects = |class: &str, path: &str| packages.objects_named(class, path);
                let context = context.with_compiled(&is_compiled).with_objects(&objects);
                project_lint::lint_selected(&context, class, &request.text, &enabled)
            }))
            .ok()
        };
        let dir = &request.game_dir;
        // Again with the packages as they are now, then without them.
        lint(self.compiled.get(dir))
            .or_else(|| {
                self.compiled.reload(dir);
                lint(self.compiled.get(dir))
            })
            .or_else(|| lint(None))
    }
}

/// The text of the file at `path`, as the parser reads it.
fn read(path: &Path) -> Option<String> {
    Some(usagi_core::source::decode(&std::fs::read(path).ok()?))
}

impl Indexed {
    fn new(roots: &[PathBuf]) -> Indexed {
        Indexed {
            index: Index::new(roots),
            files: HashMap::new(),
            project: None,
            open: HashSet::new(),
        }
    }

    /// Lists the folders again if they changed, and parses the files that
    /// changed since they were parsed. The project is built again if any
    /// did. Whether any did.
    fn refresh(&mut self, roots: &[PathBuf], precedences: &Precedences) -> bool {
        if !self.index.is_current() {
            self.index = Index::new(roots);
        }
        let listed: HashSet<&PathBuf> = self.index.files().map(|(_, path)| path).collect();
        let before = self.files.len();
        let open = &self.open;
        self.files
            .retain(|path, _| listed.contains(path) || open.contains(path));
        let mut changed = self.files.len() != before;
        let stale: Vec<(PathBuf, Option<SystemTime>)> = (listed.into_iter())
            .map(|path| (path.clone(), modified(path)))
            .filter(|(path, time)| self.files.get(path).is_none_or(|p| p.time != *time))
            .collect();
        changed |= !stale.is_empty();
        if changed {
            self.take_apart();
        }
        for (path, parsed) in parse_all(stale, precedences, true) {
            // The file's table, until its document is linted again.
            self.open.remove(&path);
            self.files.insert(path, parsed);
        }
        changed
    }

    /// Takes the tables back from the project, if it's built, to build it
    /// again.
    fn take_apart(&mut self) {
        let Some((project, _)) = self.project.take() else {
            return;
        };
        for (origin, table) in project.into_files() {
            if let Some(parsed) = self.files.get_mut(&origin.path) {
                parsed.table = Table::Here(table);
            }
        }
    }

    /// The project, with `table` as the class at `path`, and the class.
    fn project_with(&mut self, path: &Path, table: SymbolTable) -> Option<(&Project, ClassId)> {
        self.open.insert(path.to_path_buf());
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
        self.take_apart();
        let roots = (self.index.files()).map(|(root, file)| (file.clone(), root));
        let mut roots: HashMap<PathBuf, usize> = roots.collect();
        // Open documents that aren't on disk, this one among them.
        for file in self.files.keys().chain([&path.to_path_buf()]) {
            roots.entry(file.clone()).or_insert(0);
        }
        (self.files.entry(path.to_path_buf())).or_insert(Parsed {
            time: None,
            table: Table::Unparsed,
        });
        let mut current = Some(table);
        let files: Vec<(Origin, SymbolTable)> = (roots.into_iter())
            .filter_map(|(file, root)| {
                let parsed = self.files.get_mut(&file);
                let table = if file == path {
                    // The file's own table, if any, is dropped for it.
                    if let Some(parsed) = parsed {
                        parsed.table = Table::InProject;
                    }
                    current.take()?
                } else {
                    let parsed = parsed?;
                    match std::mem::replace(&mut parsed.table, Table::InProject) {
                        Table::Here(table) => table,
                        other => {
                            parsed.table = other;
                            return None;
                        }
                    }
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

    /// The project with every class's table in full, for a rename, which
    /// reads what's trimmed: [`Indexed::project_with`]'s, with the files'
    /// tables parsed again in full. It's dropped once the rename is worked
    /// out.
    fn full_project(
        &mut self,
        path: &Path,
        table: SymbolTable,
        precedences: &Precedences,
    ) -> Option<(Project, ClassId)> {
        self.project_with(path, table)?;
        let (project, classes) = self.project.as_ref()?;
        let roots: HashMap<&PathBuf, usize> = (self.index.files())
            .map(|(root, file)| (file, root))
            .collect();
        let mut files = Vec::new();
        let mut trimmed = Vec::new();
        for (file, parsed) in &self.files {
            match classes.get(file) {
                // An open document's.
                Some(&class) if !project.table(class).is_trimmed() => {
                    files.push((project.origin(class).clone(), project.table(class).clone()));
                }
                _ if matches!(parsed.table, Table::Unparsed) => {}
                _ => trimmed.push((file.clone(), parsed.time)),
            }
        }
        for (file, parsed) in parse_all(trimmed, precedences, false) {
            if let Table::Here(table) = parsed.table {
                let origin = Origin {
                    root: roots.get(&file).copied().unwrap_or(0),
                    package: package_of(&file),
                    path: file,
                };
                files.push((origin, table));
            }
        }
        let project = Project::build(files);
        let class = (project.classes()).find(|&c| project.origin(c).path == path)?;
        Some((project, class))
    }

    /// The document at `path` was closed: the project has its file's table
    /// again, parsed now, so that what it had that wasn't saved is gone.
    fn closed(&mut self, path: &Path, precedences: &Precedences) {
        if !self.open.remove(path) {
            return;
        }
        let time = modified(path);
        let mut table = parse(path, precedences, true);
        // In place, if the class and its parent are the same.
        if let Some((project, classes)) = &mut self.project
            && let Some(&class) = classes.get(path)
            && let Some(parsed) = self.files.get_mut(path)
            && let Some(file) = table.take()
        {
            match project.replace_table(class, file) {
                Ok(()) => {
                    parsed.time = time;
                    return;
                }
                Err(file) => table = Some(file),
            }
        }
        self.take_apart();
        if !self.index.files().any(|(_, file)| file == path) {
            // A document that was never saved.
            self.files.remove(path);
        } else if let Some(parsed) = self.files.get_mut(path) {
            *parsed = Parsed {
                time,
                table: Table::parsed(table),
            };
        }
    }
}

/// Parses `files`, on as many threads as there are cores, each with the
/// parser's large stack; each table trimmed, if `trim`.
fn parse_all(
    files: Vec<(PathBuf, Option<SystemTime>)>,
    precedences: &Precedences,
    trim: bool,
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
                                    table: Table::parsed(parse(path, precedences, trim)),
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

/// The table of the class file at `path`, if it can be read and parses;
/// trimmed, if `trim`, as soon as it's made, so that the memory dropped is
/// used again by the next parse.
fn parse(path: &Path, precedences: &Precedences, trim: bool) -> Option<SymbolTable> {
    let text = usagi_core::source::decode(&std::fs::read(path).ok()?);
    let options = usagi_core::ParseOptions::default();
    let parsed = std::panic::catch_unwind(|| {
        usagi_core::parse_program_with_precedences(&text, &options, precedences)
    });
    let mut table = parsed.ok()?.ok()?.symbols;
    if trim {
        table.trim();
    }
    Some(table)
}
