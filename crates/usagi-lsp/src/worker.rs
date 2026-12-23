//! The thread that parses and formats documents, off the main loop. It needs
//! the parser's large stack, and it keeps each configuration it loads, since
//! loading one reads the game's `Object` for its operators.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crossbeam_channel::{Receiver, Sender};
use lsp_server::{Message, Notification, RequestId, Response};
use lsp_types::notification::{Notification as _, ShowMessage};
use lsp_types::{MessageType, ShowMessageParams, TextEdit, Uri};
use usagi_core::format::{FormatError, FormatOptions, format_text};
use usagi_core::{Lint, ProgramResult};

use crate::analysis::{Analysis, analyse};
use crate::classes::{Ask, Target};
use crate::document::Document;
use crate::edits::Edits;
use usagi_config::{self as config, ConfigError, Overrides, Settings};

pub enum Job {
    Analyse {
        uri: Uri,
        version: i32,
        text: String,
        path: Option<PathBuf>,
    },
    Format {
        id: RequestId,
        text: String,
        path: Option<PathBuf>,
    },
    /// A configuration file changed: load them again when next needed.
    Reload,
    /// The document of a file was closed.
    Closed { path: PathBuf },
    /// Hover or go-to-definition on a name the document's own table can't
    /// resolve, found in the project's source.
    Resolve(Box<Resolve>),
    /// Inlay hints, from the project's source. The worker fills in the
    /// roots and precedences.
    Hints(Box<crate::project::Hints>),
    /// A rename of a class member, from the project's source. The worker
    /// fills in the roots, precedences and workspace.
    Rename(Box<crate::project::Rename>),
    /// Completion of a name in code, from the project's source.
    Complete(Box<crate::members::Complete>),
    /// The details of an item of the last completion of a name in code.
    ResolveItem {
        id: RequestId,
        item: Box<lsp_types::CompletionItem>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    Hover,
    Definition,
    /// The signature of the function called, with the argument the cursor
    /// is at.
    Signature(usize),
}

pub struct Resolve {
    pub id: RequestId,
    pub want: Want,
    pub uri: Uri,
    pub path: Option<PathBuf>,
    /// The document's last tree and the text it was parsed from, and the
    /// edits since.
    pub tree: Option<(Arc<ProgramResult>, Arc<str>)>,
    pub edits: Edits,
    /// The document's text as it is now.
    pub text: String,
    pub target: Target,
    /// The name's span in `text`.
    pub name: Range<usize>,
}

/// What the worker and the lookups thread send the main loop.
pub enum Done {
    Analysed(Analysed),
    Classified(Classified),
    Linted(crate::project::Linted),
    /// A game's packages changed: what the project lints said of open
    /// documents may be out of date.
    PackagesChanged,
}

/// What the names a document uses but doesn't declare are, by where each
/// starts in a version of its text.
pub struct Classified {
    pub uri: Uri,
    pub version: i32,
    pub classes: Vec<(usize, crate::semantic::Class)>,
}

/// A finished analysis, for the main loop.
pub struct Analysed {
    pub uri: Uri,
    pub version: i32,
    pub analysis: Analysis,
}

/// Starts the worker. It runs until `jobs` is closed.
pub fn spawn(
    jobs: Receiver<Job>,
    results: Sender<Done>,
    client: Sender<Message>,
    roots: Vec<PathBuf>,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("usagi-lsp-worker".to_string())
        .stack_size(usagi_core::STACK_SIZE)
        .spawn(move || {
            let (lookups, asked) = crossbeam_channel::unbounded();
            let classes = crate::classes::spawn(asked, client.clone(), results.clone());
            let (projects, linting) = crossbeam_channel::unbounded();
            let project = crate::project::spawn(linting, client.clone(), results.clone());
            let mut worker = Worker {
                client,
                roots,
                configs: HashMap::new(),
                lookups,
                projects,
                warmed: HashSet::new(),
            };
            while let Ok(job) = jobs.recv() {
                // Of the analyses waiting, only each document's latest counts.
                let mut batch: Vec<Job> = std::iter::once(job).chain(jobs.try_iter()).collect();
                let mut seen = Vec::new();
                for i in (0..batch.len()).rev() {
                    if let Job::Analyse { uri, .. } = &batch[i] {
                        if seen.contains(uri) {
                            batch.remove(i);
                        } else {
                            seen.push(uri.clone());
                        }
                    }
                }
                for job in batch {
                    worker.run(job, &results);
                }
            }
            // Closing its queue finishes the lookups thread.
            drop(worker);
            let _ = classes.join();
            let _ = project.join();
        })
        .expect("the worker thread starts")
}

/// A configuration, as `usagi lint` and `usagi format` would load it for a
/// file.
struct Config {
    settings: Settings,
    format: Result<FormatOptions, String>,
}

struct Worker {
    client: Sender<Message>,
    roots: Vec<PathBuf>,
    /// By the configuration file's path, or the folder of a file that has
    /// none.
    configs: HashMap<PathBuf, Arc<Config>>,
    /// The thread that looks names up in the project's classes.
    lookups: Sender<Ask>,
    /// The thread that runs the project lints.
    projects: Sender<crate::project::Ask>,
    /// The classes whose parents have been read, by the source roots.
    warmed: HashSet<(Vec<PathBuf>, String)>,
}

impl Worker {
    fn run(&mut self, job: Job, results: &Sender<Done>) {
        match job {
            Job::Analyse {
                uri,
                version,
                text,
                path,
            } => {
                let config = self.config(path.as_deref());
                let analysis = analyse(&text, path.as_deref(), &config.settings);
                // Read the class's parents now, for the first lookup.
                let parent =
                    (analysis.tree.as_ref()).and_then(|tree| tree.symbols.class()?.parent.clone());
                if let Some(parent) = parent {
                    let roots = self.source_roots(path.as_deref());
                    if self.warmed.insert((roots.clone(), parent.to_lowercase())) {
                        let _ = self.lookups.send(Ask::Warm {
                            roots,
                            precedences: config.settings.precedences.clone(),
                            class: parent.to_string(),
                        });
                    }
                }
                // Then what the names from other classes are, once the main
                // loop has the tree.
                let classify = (analysis.tree.as_ref()).map(|tree| Ask::Classify {
                    uri: uri.clone(),
                    version,
                    path: path.clone().unwrap_or_default(),
                    roots: self.source_roots(path.as_deref()),
                    precedences: config.settings.precedences.clone(),
                    table: Box::new(tree.symbols.clone()),
                });
                // And the project lints enabled for the file, if any.
                let lints: Vec<Lint> = match (&path, &analysis.tree) {
                    (Some(path), Some(_)) => (Lint::ALL.iter().copied())
                        .filter(|&lint| {
                            lint.needs_project() && config.settings.is_enabled(path, lint)
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                let roots = self.source_roots(path.as_deref());
                let lint = match (&path, &analysis.tree) {
                    (Some(path), Some(tree)) if !lints.is_empty() && !roots.is_empty() => {
                        Some(crate::project::Request {
                            uri: uri.clone(),
                            version,
                            path: path.clone(),
                            text: text.clone(),
                            table: tree.symbols.clone(),
                            roots,
                            precedences: config.settings.precedences.clone(),
                            game_dir: config.settings.game_dir.clone(),
                            lints,
                        })
                    }
                    _ => None,
                };
                let _ = results.send(Done::Analysed(Analysed {
                    uri,
                    version,
                    analysis,
                }));
                if let Some(classify) = classify {
                    let _ = self.lookups.send(classify);
                }
                if let Some(request) = lint {
                    let _ = self
                        .projects
                        .send(crate::project::Ask::Lint(Box::new(request)));
                }
            }
            Job::Format { id, text, path } => {
                let config = self.config(path.as_deref());
                let edits = match &config.format {
                    Ok(options) => self.format(&text, options),
                    Err(message) => {
                        self.show(MessageType::ERROR, message.clone());
                        None
                    }
                };
                let _ = self.client.send(Response::new_ok(id, edits).into());
            }
            Job::Reload => self.configs.clear(),
            Job::Closed { path } => {
                let config = self.config(Some(&path));
                let precedences = config.settings.precedences.clone();
                let _ = (self.projects).send(crate::project::Ask::Closed { path, precedences });
            }
            Job::Hints(mut hints) => {
                let config = self.config(hints.path.as_deref());
                hints.roots = self.source_roots(hints.path.as_deref());
                hints.precedences = config.settings.precedences.clone();
                let _ = self.projects.send(crate::project::Ask::Hints(hints));
            }
            Job::Rename(mut rename) => {
                let config = self.config(rename.path.as_deref());
                rename.roots = self.source_roots(rename.path.as_deref());
                rename.precedences = config.settings.precedences.clone();
                rename.workspace = self.roots.clone();
                let _ = self.projects.send(crate::project::Ask::Rename(rename));
            }
            Job::Complete(job) => {
                let config = self.config(job.path.as_deref());
                let _ = self.lookups.send(Ask::Complete {
                    roots: self.source_roots(job.path.as_deref()),
                    precedences: config.settings.precedences.clone(),
                    job,
                });
            }
            Job::ResolveItem { id, item } => {
                let _ = self.lookups.send(Ask::ResolveItem { id, item });
            }
            Job::Resolve(job) => {
                let config = self.config(job.path.as_deref());
                let _ = self.lookups.send(Ask::Resolve {
                    roots: self.source_roots(job.path.as_deref()),
                    precedences: config.settings.precedences.clone(),
                    job,
                });
            }
        }
    }

    /// The source roots of the game the file at `path` is in, the mod's
    /// first.
    fn source_roots(&self, path: Option<&Path>) -> Vec<PathBuf> {
        let dir = path
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| self.roots.first().cloned());
        let game = dir.and_then(|dir| crate::library::find_game(&dir));
        game.map(|g| g.mod_root.into_iter().chain([g.root]).collect())
            .unwrap_or_default()
    }

    fn format(&self, text: &str, options: &FormatOptions) -> Option<Vec<TextEdit>> {
        match format_text(text, options) {
            Ok(formatted) if formatted == text => Some(Vec::new()),
            Ok(formatted) => {
                let range = Document::new(text.to_string(), 0).full_range();
                Some(vec![TextEdit::new(range, formatted)])
            }
            // The syntax error is already shown.
            Err(FormatError::Parse(_)) => None,
            Err(e) => {
                self.show(
                    MessageType::WARNING,
                    format!("usagi can't format this file: {e}"),
                );
                None
            }
        }
    }

    /// The configuration for the file at `path`: found from its folder, as
    /// the CLI finds it from the current directory. A document that isn't a
    /// file takes the first workspace folder's.
    fn config(&mut self, path: Option<&Path>) -> Arc<Config> {
        let dir = path
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| self.roots.first().cloned())
            .unwrap_or_else(|| std::env::temp_dir());
        let key = config::find(&dir).unwrap_or_else(|| dir.clone());
        if let Some(config) = self.configs.get(&key) {
            return config.clone();
        }
        let config = match load(&dir, false) {
            Ok(config) => config,
            Err(ConfigError(message)) => {
                self.show(MessageType::ERROR, message);
                load(&dir, true).expect("the default configuration is valid")
            }
        };
        let config = Arc::new(config);
        self.configs.insert(key, config.clone());
        config
    }

    fn show(&self, typ: MessageType, message: String) {
        let params = ShowMessageParams { typ, message };
        let notification = Notification::new(ShowMessage::METHOD.to_string(), params);
        let _ = self.client.send(notification.into());
    }
}

fn load(dir: &Path, disabled: bool) -> Result<Config, ConfigError> {
    let loaded = config::with_default_mod(config::load(None, disabled, dir)?)?;
    let settings = Settings::new(&loaded, Overrides::default(), dir)?;
    let format = config::format_options_with(&loaded, settings.precedences.clone())
        .map_err(|ConfigError(e)| e);
    Ok(Config { settings, format })
}
