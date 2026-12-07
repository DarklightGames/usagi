//! The thread that parses and formats documents, off the main loop. It needs
//! the parser's large stack, and it keeps each configuration it loads, since
//! loading one reads the game's `Object` for its operators.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crossbeam_channel::{Receiver, Sender};
use lsp_server::{Message, Notification, RequestId, Response};
use lsp_types::notification::{Notification as _, ShowMessage};
use lsp_types::{MessageType, ShowMessageParams, TextEdit, Uri};
use usagi_core::format::{FormatError, FormatOptions, format_text};

use crate::analysis::{Analysis, analyse};
use crate::document::Document;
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
    results: Sender<Analysed>,
    client: Sender<Message>,
    roots: Vec<PathBuf>,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("usagi-lsp-worker".to_string())
        .stack_size(usagi_core::STACK_SIZE)
        .spawn(move || {
            let mut worker = Worker {
                client,
                roots,
                configs: HashMap::new(),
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
}

impl Worker {
    fn run(&mut self, job: Job, results: &Sender<Analysed>) {
        match job {
            Job::Analyse {
                uri,
                version,
                text,
                path,
            } => {
                let config = self.config(path.as_deref());
                let analysis = analyse(&text, path.as_deref(), &config.settings);
                let _ = results.send(Analysed {
                    uri,
                    version,
                    analysis,
                });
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
        }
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
