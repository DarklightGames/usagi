//! The main loop: the documents, what was last found in each, and the
//! messages from the editor and the worker.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, select};
use lsp_server::{Connection, ErrorCode, Message, Notification, Request, RequestId, Response};
use lsp_types::notification::{
    DidChangeTextDocument, DidChangeWatchedFiles, DidCloseTextDocument, DidOpenTextDocument,
    Notification as _, PublishDiagnostics,
};
use lsp_types::request::{
    CodeActionRequest, Completion, DocumentSymbolRequest, Formatting, GotoDefinition, HoverRequest,
    InlayHintRequest, PrepareRenameRequest, References, Rename, Request as _,
    ResolveCompletionItem, SemanticTokensFullRequest, SemanticTokensRefresh, SignatureHelpRequest,
};
use lsp_types::{
    CodeAction, CodeActionKind, CodeActionOrCommand, CodeActionParams, CompletionItem,
    CompletionParams, Diagnostic, DiagnosticSeverity, DocumentFormattingParams,
    DocumentSymbolParams, DocumentSymbolResponse, GotoDefinitionParams, Hover, HoverContents,
    HoverParams, InlayHintParams, Location, MarkupContent, MarkupKind, NumberOrString,
    PrepareRenameResponse, PublishDiagnosticsParams, Range, ReferenceParams, RenameParams,
    SemanticTokens, SemanticTokensParams, SignatureHelpParams, TextDocumentPositionParams,
    TextEdit, Uri, WorkspaceEdit,
};
use usagi_core::{Applicability, Fix, Lint, ProgramError, ProgramErrorSeverity};

use crate::classes::Target;
use crate::completion;
use crate::document::Document;
use crate::edits::Edits;
use crate::navigation::{self, Tree};
use crate::semantic::{self, Names};
use crate::uri_to_path;
use crate::worker::{Analysed, Classified, Done, Job, Resolve, Want};

/// How long to wait after a change before parsing, so that typing doesn't
/// parse on every key.
const DEBOUNCE: Duration = Duration::from_millis(250);

/// The kind of the action that applies every safe fix in a file, which an
/// editor can run on save (`source.fixAll`).
pub const FIX_ALL: &str = "source.fixAll.usagi";

/// The problems last reported for a document, and the version they're for.
struct Reported {
    version: i32,
    problems: Vec<ProgramError>,
}

pub struct Server {
    client: Sender<Message>,
    jobs: Sender<Job>,
    results: Receiver<Done>,
    /// Completions and hovers over objects' paths, for the packages thread.
    completions: Sender<completion::Work>,
    documents: HashMap<Uri, Document>,
    /// When each document with changes waiting should be parsed.
    due: HashMap<Uri, Instant>,
    reported: HashMap<Uri, Reported>,
    /// Each document's last tree, from the last time it parsed.
    trees: HashMap<Uri, Tree>,
    /// Outline requests for documents that haven't parsed yet, answered
    /// when they have: an empty answer would stay in the editor (its
    /// breadcrumbs and sticky scroll) until the next edit.
    outlines: HashMap<Uri, Vec<RequestId>>,
    /// What the names in each document are, from its last tree, for
    /// highlighting.
    names: HashMap<Uri, Names>,
    /// Whether the editor can be asked to fetch highlighting again
    /// (`workspace/semanticTokens/refresh`), when a parse finds out more.
    refresh: bool,
    /// The id of the last request sent to the editor.
    last_request: i32,
    /// Whether the editor takes the range completion items replace from
    /// the list's defaults.
    item_defaults: bool,
    /// Whether the editor can rename files as part of an edit.
    rename_files: bool,
}

impl Server {
    pub fn new(
        client: Sender<Message>,
        jobs: Sender<Job>,
        results: Receiver<Done>,
        completions: Sender<completion::Work>,
        refresh: bool,
        item_defaults: bool,
        rename_files: bool,
    ) -> Self {
        Server {
            client,
            jobs,
            results,
            completions,
            documents: HashMap::new(),
            due: HashMap::new(),
            reported: HashMap::new(),
            trees: HashMap::new(),
            outlines: HashMap::new(),
            names: HashMap::new(),
            refresh,
            last_request: 0,
            item_defaults,
            rename_files,
        }
    }

    /// Runs until the editor shuts the server down, or the connection
    /// closes.
    pub fn run(mut self, connection: &Connection) -> Result<(), String> {
        loop {
            let next = self.due.values().min().copied();
            let timer = next.map_or_else(crossbeam_channel::never, crossbeam_channel::at);
            select! {
                recv(connection.receiver) -> message => {
                    let Ok(message) = message else { return Ok(()) };
                    match message {
                        Message::Request(request) => {
                            if connection.handle_shutdown(&request).map_err(|e| e.to_string())? {
                                return Ok(());
                            }
                            self.request(request);
                        }
                        Message::Notification(notification) => self.notification(notification),
                        Message::Response(_) => {}
                    }
                }
                recv(self.results) -> done => match done {
                    Ok(Done::Analysed(analysed)) => self.analysed(analysed),
                    Ok(Done::Classified(classified)) => self.classified(classified),
                    Ok(Done::Linted(linted)) => self.linted(linted),
                    Ok(Done::PackagesChanged) => self.analyse_all(),
                    Err(_) => {}
                },
                recv(timer) -> _ => self.start_due(),
            }
        }
    }

    fn request(&mut self, request: Request) {
        let id = request.id.clone();
        let response = match request.method.as_str() {
            Formatting::METHOD => {
                let params: DocumentFormattingParams = match params(request) {
                    Ok(params) => params,
                    Err(response) => return self.respond(response),
                };
                match self.documents.get(&params.text_document.uri) {
                    Some(document) => {
                        let path = uri_to_path(&params.text_document.uri);
                        let text = document.text.clone();
                        // The worker answers.
                        let _ = self.jobs.send(Job::Format { id, text, path });
                        return;
                    }
                    None => Response::new_ok(id, None::<Vec<TextEdit>>),
                }
            }
            CodeActionRequest::METHOD => match params::<CodeActionParams>(request) {
                Ok(params) => Response::new_ok(id, self.code_actions(&params)),
                Err(response) => response,
            },
            Completion::METHOD => {
                let params: CompletionParams = match params(request) {
                    Ok(params) => params,
                    Err(response) => return self.respond(response),
                };
                let position = params.text_document_position;
                let uri = &position.text_document.uri;
                let found = self.documents.get(uri).and_then(|document| {
                    let offset = document.offset(position.position);
                    let context = completion::context(&document.text, offset)?;
                    Some((document, context))
                });
                match found {
                    Some((document, context)) => {
                        let job = completion::Job {
                            id,
                            dir: uri_to_path(uri).and_then(|p| p.parent().map(Into::into)),
                            range: document.range(context.replace.clone()),
                            replaced: document.text[context.replace.clone()].to_string(),
                            context,
                        };
                        // The packages thread answers.
                        let _ = self.completions.send(completion::Work::Complete(job));
                        return;
                    }
                    None if self.complete(id.clone(), &position) => return,
                    None => Response::new_ok(id, ()),
                }
            }
            ResolveCompletionItem::METHOD => match params::<CompletionItem>(request) {
                // Only names in code have more to show; the lookups thread
                // answers.
                Ok(item) if item.data.is_some() => {
                    let item = Box::new(item);
                    let _ = self.jobs.send(Job::ResolveItem { id, item });
                    return;
                }
                Ok(item) => Response::new_ok(id, item),
                Err(response) => response,
            },
            HoverRequest::METHOD => match params::<HoverParams>(request) {
                Ok(params) => {
                    let position = &params.text_document_position_params;
                    // An object's path: the packages thread answers. A
                    // class's is the source's.
                    let uri = &position.text_document.uri;
                    let reference = self.documents.get(uri).and_then(|document| {
                        let offset = document.offset(position.position);
                        let reference = completion::reference_at(&document.text, offset)
                            .filter(|r| !r.class.eq_ignore_ascii_case("class"))?;
                        Some((document.range(reference.span.clone()), reference))
                    });
                    if let Some((range, reference)) = reference {
                        let job = completion::HoverJob {
                            id,
                            dir: uri_to_path(uri).and_then(|p| p.parent().map(Into::into)),
                            reference,
                            range,
                        };
                        let _ = self.completions.send(completion::Work::Hover(job));
                        return;
                    }
                    let hover = self.at(position).and_then(|(document, tree, offset)| {
                        let (markdown, name) = tree.hover(offset)?;
                        Some(Hover {
                            contents: HoverContents::Markup(MarkupContent {
                                kind: MarkupKind::Markdown,
                                value: markdown,
                            }),
                            range: Some(document.range(name)),
                        })
                    });
                    if hover.is_none() && self.resolve(id.clone(), Want::Hover, position) {
                        return;
                    }
                    Response::new_ok(id, hover)
                }
                Err(response) => response,
            },
            GotoDefinition::METHOD => match params::<GotoDefinitionParams>(request) {
                Ok(params) => {
                    let position = &params.text_document_position_params;
                    let found = self.at(position).and_then(|(document, tree, offset)| {
                        let span = tree.definition(offset)?;
                        let uri = position.text_document.uri.clone();
                        Some(Location::new(uri, document.range(span)))
                    });
                    if found.is_none() && self.resolve(id.clone(), Want::Definition, position) {
                        return;
                    }
                    Response::new_ok(id, found)
                }
                Err(response) => response,
            },
            References::METHOD => match params::<ReferenceParams>(request) {
                Ok(params) => {
                    let position = &params.text_document_position;
                    let declaration = params.context.include_declaration;
                    let found = self.at(position).map(|(document, tree, offset)| {
                        let uri = &position.text_document.uri;
                        (tree.references(offset, declaration).into_iter())
                            .map(|span| Location::new(uri.clone(), document.range(span)))
                            .collect::<Vec<_>>()
                    });
                    Response::new_ok(id, found)
                }
                Err(response) => response,
            },
            PrepareRenameRequest::METHOD => match params::<TextDocumentPositionParams>(request) {
                Ok(position) => {
                    if let Some(sent) = self.rename_in_project(&id, &position, None) {
                        return sent;
                    }
                    let found = match self.at(&position) {
                        Some((document, tree, offset)) => {
                            tree.prepare_rename(offset).map(|(placeholder, name)| {
                                PrepareRenameResponse::RangeWithPlaceholder {
                                    range: document.range(name),
                                    placeholder,
                                }
                            })
                        }
                        None => Err("nothing has been parsed yet".to_string()),
                    };
                    match found {
                        Ok(found) => Response::new_ok(id, found),
                        Err(message) => {
                            Response::new_err(id, ErrorCode::RequestFailed as i32, message)
                        }
                    }
                }
                Err(response) => response,
            },
            Rename::METHOD => match params::<RenameParams>(request) {
                Ok(params) => {
                    let position = &params.text_document_position;
                    let uri = &position.text_document.uri;
                    if let Some(sent) =
                        self.rename_in_project(&id, position, Some(params.new_name.clone()))
                    {
                        return sent;
                    }
                    let found = match self.at(position) {
                        Some((document, tree, offset)) => {
                            tree.rename(offset, &params.new_name).map(|spans| {
                                spans
                                    .into_iter()
                                    .map(|span| {
                                        TextEdit::new(document.range(span), params.new_name.clone())
                                    })
                                    .collect::<Vec<_>>()
                            })
                        }
                        None => Err("nothing has been parsed yet".to_string()),
                    };
                    match found {
                        Ok(edits) => Response::new_ok(
                            id,
                            WorkspaceEdit {
                                changes: Some(HashMap::from([(uri.clone(), edits)])),
                                ..WorkspaceEdit::default()
                            },
                        ),
                        Err(message) => {
                            Response::new_err(id, ErrorCode::RequestFailed as i32, message)
                        }
                    }
                }
                Err(response) => response,
            },
            SignatureHelpRequest::METHOD => match params::<SignatureHelpParams>(request) {
                Ok(params) => {
                    let position = &params.text_document_position_params;
                    match self.signature(id.clone(), position) {
                        Some(response) => response,
                        None => return,
                    }
                }
                Err(response) => response,
            },
            InlayHintRequest::METHOD => {
                let params: InlayHintParams = match params(request) {
                    Ok(params) => params,
                    Err(response) => return self.respond(response),
                };
                let uri = &params.text_document.uri;
                match (self.documents.get(uri), self.trees.get(uri)) {
                    (Some(document), Some(tree)) => {
                        let hints = crate::project::Hints {
                            id,
                            path: uri_to_path(uri),
                            table: tree.result.symbols.clone(),
                            edits: tree.edits.clone(),
                            text: document.text.clone(),
                            range: params.range,
                            roots: Vec::new(),
                            precedences: Default::default(),
                        };
                        // The project thread answers.
                        let _ = self.jobs.send(Job::Hints(Box::new(hints)));
                        return;
                    }
                    _ => Response::new_ok(id, Vec::<lsp_types::InlayHint>::new()),
                }
            }
            DocumentSymbolRequest::METHOD => match params::<DocumentSymbolParams>(request) {
                Ok(params) => {
                    let uri = params.text_document.uri;
                    if self.documents.contains_key(&uri) && !self.trees.contains_key(&uri) {
                        self.outlines.entry(uri).or_default().push(id);
                        return;
                    }
                    self.outline(id, &uri)
                }
                Err(response) => response,
            },
            SemanticTokensFullRequest::METHOD => match params::<SemanticTokensParams>(request) {
                Ok(params) => {
                    let uri = &params.text_document.uri;
                    let tokens = self.documents.get(uri).map(|document| SemanticTokens {
                        result_id: None,
                        data: semantic::tokens(document, self.names.get(uri)),
                    });
                    Response::new_ok(id, tokens)
                }
                Err(response) => response,
            },
            _ => Response::new_err(
                id,
                ErrorCode::MethodNotFound as i32,
                format!("unsupported request: {}", request.method),
            ),
        };
        self.respond(response);
    }

    /// Sends a rename of something other than a local or argument to the
    /// project thread, which answers. `None` if it's the tree's to answer.
    fn rename_in_project(
        &self,
        id: &RequestId,
        position: &TextDocumentPositionParams,
        new_name: Option<String>,
    ) -> Option<()> {
        let (document, tree, offset) = self.at(position)?;
        if tree.is_local_at(offset) {
            return None;
        }
        let uri = &position.text_document.uri;
        if !tree.edits.is_empty() {
            self.respond(Response::new_err(
                id.clone(),
                ErrorCode::RequestFailed as i32,
                "the document has changes the last parse hasn't seen: try again in a moment"
                    .to_string(),
            ));
            return Some(());
        }
        let open = (self.documents.iter())
            .filter(|(other, _)| *other != uri)
            .filter_map(|(other, document)| Some((uri_to_path(other)?, document.text.clone())))
            .collect();
        let rename = crate::project::Rename {
            id: id.clone(),
            uri: uri.clone(),
            path: uri_to_path(uri),
            text: document.text.clone(),
            table: tree.result.symbols.clone(),
            offset,
            new_name,
            rename_files: self.rename_files,
            open,
            workspace: Vec::new(),
            roots: Vec::new(),
            precedences: Default::default(),
        };
        let _ = self.jobs.send(Job::Rename(Box::new(rename)));
        Some(())
    }

    /// The document at `position`, its last tree, and the position's
    /// offset in it as it is now.
    fn at(&self, position: &TextDocumentPositionParams) -> Option<(&Document, &Tree, usize)> {
        let uri = &position.text_document.uri;
        let document = self.documents.get(uri)?;
        let tree = self.trees.get(uri)?;
        Some((document, tree, document.offset(position.position)))
    }

    /// The help for the call the cursor is in the arguments of: from the
    /// last tree if the file declares the function, or else the worker looks
    /// for it in the project's source. `None` once it's the worker's to
    /// answer.
    fn signature(&self, id: RequestId, position: &TextDocumentPositionParams) -> Option<Response> {
        let uri = &position.text_document.uri;
        let nothing = |id| Some(Response::new_ok(id, None::<lsp_types::SignatureHelp>));
        let Some(document) = self.documents.get(uri) else {
            return nothing(id);
        };
        let offset = document.offset(position.position);
        let Some(site) = crate::signature::call_at(&document.text, offset) else {
            return nothing(id);
        };
        let tree = self.trees.get(uri);
        if let Some(label) = tree.and_then(|tree| tree.signature(site.name.start)) {
            let help = crate::signature::help(label, site.active);
            return Some(Response::new_ok(id, help));
        }
        // What the tree doesn't resolve, or what's been typed since: the
        // name as an inherited function, unless the tree knows what else.
        let target = (tree.and_then(|tree| tree.target_at(site.name.start)))
            .map(|(target, _)| target)
            .unwrap_or_else(|| {
                let name = &document.text[site.name.clone()];
                Target::Use(usagi_core::symbols::UnresolvedUse {
                    name: usagi_core::ast::Identifier::new(name),
                    span: usagi_core::ast::AstSpan {
                        start: site.name.start,
                        end: site.name.end,
                        line: None,
                    },
                    scope: usagi_core::symbols::ScopeId::CLASS,
                    namespaces: vec![usagi_core::symbols::Namespace::Function],
                    kind: usagi_core::symbols::ReferenceKind::Call,
                    instance: true,
                })
            });
        let job = Resolve {
            id,
            want: Want::Signature(site.active),
            uri: uri.clone(),
            path: uri_to_path(uri),
            tree: tree.map(|tree| (tree.result.clone(), tree.text.clone())),
            edits: tree.map(|tree| tree.edits.clone()).unwrap_or_default(),
            text: document.text.clone(),
            target,
            name: site.name,
        };
        let _ = self.jobs.send(Job::Resolve(Box::new(job)));
        None
    }

    /// Hands a name the document's own table can't resolve to the worker,
    /// to look for in the project's source: an inherited name or another
    /// object's member, from the last tree, or else a word that may name a
    /// class. Whether there was one; the worker answers.
    fn resolve(&self, id: RequestId, want: Want, position: &TextDocumentPositionParams) -> bool {
        let uri = &position.text_document.uri;
        let Some(document) = self.documents.get(uri) else {
            return false;
        };
        let offset = document.offset(position.position);
        let tree = self.trees.get(uri);
        let Some((target, name)) = (tree.and_then(|tree| tree.target_at(offset)))
            .or_else(|| navigation::word_at(&document.text, offset))
        else {
            return false;
        };
        let job = Resolve {
            id,
            want,
            uri: uri.clone(),
            path: uri_to_path(uri),
            tree: tree.map(|tree| (tree.result.clone(), tree.text.clone())),
            edits: tree.map(|tree| tree.edits.clone()).unwrap_or_default(),
            text: document.text.clone(),
            target,
            name,
        };
        let _ = self.jobs.send(Job::Resolve(Box::new(job)));
        true
    }

    /// Hands a name being typed in code to the worker, to look up what it
    /// can be in the document's last tree and the project's source. Whether
    /// one can be typed there; the lookups thread answers.
    fn complete(&self, id: RequestId, position: &TextDocumentPositionParams) -> bool {
        let uri = &position.text_document.uri;
        let (Some(document), Some(tree)) = (self.documents.get(uri), self.trees.get(uri)) else {
            return false;
        };
        let offset = document.offset(position.position);
        let Some(context) = crate::members::context(&document.text, offset) else {
            return false;
        };
        let job = crate::members::Complete {
            id,
            path: uri_to_path(uri),
            tree: (tree.result.clone(), tree.text.clone()),
            edits: tree.edits.clone(),
            text: document.text.clone(),
            offset,
            context,
            defaults: self.item_defaults,
        };
        let _ = self.jobs.send(Job::Complete(Box::new(job)));
        true
    }

    /// The document's outline, from its last tree.
    fn outline(&self, id: RequestId, uri: &Uri) -> Response {
        let symbols = (self.documents.get(uri).zip(self.trees.get(uri)))
            .map(|(document, tree)| crate::outline::symbols(document, tree));
        Response::new_ok(id, symbols.map(DocumentSymbolResponse::Nested))
    }

    /// Answers the outline requests waiting for the document's first tree:
    /// once it has parsed, or failed to, or closed.
    fn answer_outlines(&mut self, uri: &Uri) {
        for id in self.outlines.remove(uri).unwrap_or_default() {
            self.respond(self.outline(id, uri));
        }
    }

    fn respond(&self, response: Response) {
        let _ = self.client.send(response.into());
    }

    fn notification(&mut self, notification: Notification) {
        match notification.method.as_str() {
            DidOpenTextDocument::METHOD => {
                let Some(params) =
                    notification_params::<lsp_types::DidOpenTextDocumentParams>(notification)
                else {
                    return;
                };
                let item = params.text_document;
                self.documents
                    .insert(item.uri.clone(), Document::new(item.text, item.version));
                self.due.insert(item.uri, Instant::now());
            }
            DidChangeTextDocument::METHOD => {
                let Some(params) =
                    notification_params::<lsp_types::DidChangeTextDocumentParams>(notification)
                else {
                    return;
                };
                let uri = params.text_document.uri;
                if let Some(document) = self.documents.get_mut(&uri) {
                    let mut ignored = Edits::default();
                    let edits = match self.trees.get_mut(&uri) {
                        Some(tree) => &mut tree.edits,
                        None => &mut ignored,
                    };
                    document.apply(params.content_changes, params.text_document.version, edits);
                    self.due.insert(uri, Instant::now() + DEBOUNCE);
                }
            }
            DidCloseTextDocument::METHOD => {
                let Some(params) =
                    notification_params::<lsp_types::DidCloseTextDocumentParams>(notification)
                else {
                    return;
                };
                let uri = params.text_document.uri;
                if let Some(path) = uri_to_path(&uri) {
                    let _ = self.jobs.send(Job::Closed { path });
                }
                self.documents.remove(&uri);
                self.due.remove(&uri);
                self.reported.remove(&uri);
                self.trees.remove(&uri);
                self.answer_outlines(&uri);
                self.names.remove(&uri);
                self.publish(uri, Vec::new(), None);
            }
            DidChangeWatchedFiles::METHOD => {
                // The client watches only configuration files.
                let _ = self.jobs.send(Job::Reload);
                self.analyse_all();
            }
            _ => {}
        }
    }

    /// Has every open document parsed and linted again now, as something
    /// besides its text changed.
    fn analyse_all(&mut self) {
        let now = Instant::now();
        for uri in self.documents.keys() {
            self.due.insert(uri.clone(), now);
        }
    }

    /// Hands the documents whose wait is over to the worker.
    fn start_due(&mut self) {
        let now = Instant::now();
        let due: Vec<Uri> = (self.due.iter())
            .filter(|(_, at)| **at <= now)
            .map(|(uri, _)| uri.clone())
            .collect();
        for uri in due {
            self.due.remove(&uri);
            if let Some(document) = self.documents.get(&uri) {
                let _ = self.jobs.send(Job::Analyse {
                    path: uri_to_path(&uri),
                    version: document.version,
                    text: document.text.clone(),
                    uri,
                });
            }
        }
    }

    fn analysed(&mut self, analysed: Analysed) {
        let Analysed {
            uri,
            version,
            analysis,
        } = analysed;
        // A result for text that has changed since is dropped: its spans
        // don't fit the text any more, and a newer parse is on its way.
        let Some(document) = self.documents.get(&uri) else {
            return;
        };
        if document.version != version {
            return;
        }
        let mut diagnostics: Vec<Diagnostic> = analysis
            .problems
            .iter()
            .map(|problem| diagnostic(document, problem))
            .collect();
        // While the text doesn't parse, the problems the last tree had stay,
        // where their text is now, unless it was edited; and when it does,
        // the project lints' stay until they've run on the new tree.
        let stays = |problem: &&ProgramError| {
            analysis.tree.is_none() || problem.lint.is_some_and(Lint::needs_project)
        };
        if let Some(tree) = self.trees.get(&uri) {
            diagnostics.extend(tree.problems.iter().filter(stays).filter_map(|problem| {
                let span = problem.span.start..problem.span.end.max(problem.span.start);
                let span = tree.edits.forward_span(span)?;
                let mut moved = problem.clone();
                moved.span.start = span.start;
                moved.span.end = span.end;
                Some(diagnostic(document, &moved))
            }));
        }
        self.publish(uri.clone(), diagnostics, Some(version));
        let problems = analysis.problems;
        if let Some(tree) = analysis.tree {
            let names = Names::new(version, &tree);
            self.names.insert(uri.clone(), names);
            self.trees.insert(
                uri.clone(),
                Tree {
                    result: Arc::new(tree),
                    text: document.text.as_str().into(),
                    problems: problems.clone(),
                    edits: Edits::default(),
                },
            );
            // The names can now be coloured by what they refer to.
            self.refresh_tokens();
        }
        self.answer_outlines(&uri);
        // Only the problems of this version have fixes that fit the text.
        self.reported.insert(uri, Reported { version, problems });
    }

    /// The project lints' problems in a version of a document. They come
    /// after that version's analysis, on the same queue; if the document
    /// has changed since, they're dropped, and the next ones are on their
    /// way.
    fn linted(&mut self, linted: crate::project::Linted) {
        let Some(document) = self.documents.get(&linted.uri) else {
            return;
        };
        let Some(reported) = (self.reported.get_mut(&linted.uri))
            .filter(|r| r.version == linted.version && document.version == linted.version)
        else {
            return;
        };
        reported.problems.extend(linted.problems.iter().cloned());
        let diagnostics = (reported.problems.iter())
            .map(|problem| diagnostic(document, problem))
            .collect();
        if let Some(tree) = self.trees.get_mut(&linted.uri) {
            tree.problems.extend(linted.problems);
        }
        self.publish(linted.uri, diagnostics, Some(linted.version));
    }

    /// What the lookups found the names from other classes in a version of
    /// a document are. It comes after that version's tree, on the same
    /// queue: the worker sends the tree before it asks for this. If the
    /// document has parsed again since, it's out of date, and the next one
    /// is on its way.
    fn classified(&mut self, classified: Classified) {
        if let Some(names) = (self.names.get_mut(&classified.uri))
            .filter(|names| names.version == classified.version)
        {
            names.classified(&classified.classes);
            self.refresh_tokens();
        }
    }

    /// Asks the editor to fetch the tokens again, if it can.
    fn refresh_tokens(&mut self) {
        if self.refresh {
            self.last_request += 1;
            let request = Request::new(
                self.last_request.into(),
                SemanticTokensRefresh::METHOD.to_string(),
                (),
            );
            let _ = self.client.send(request.into());
        }
    }

    fn publish(&self, uri: Uri, diagnostics: Vec<Diagnostic>, version: Option<i32>) {
        let params = PublishDiagnosticsParams {
            uri,
            diagnostics,
            version,
        };
        let notification = Notification::new(PublishDiagnostics::METHOD.to_string(), params);
        let _ = self.client.send(notification.into());
    }

    /// The fixes of the problems in `params.range`, and one action that
    /// applies every safe fix in the file. None if the document has changed
    /// since its problems were found, since their fixes' offsets would be
    /// out of date.
    fn code_actions(&self, params: &CodeActionParams) -> Vec<CodeActionOrCommand> {
        let uri = &params.text_document.uri;
        let (Some(document), Some(reported)) = (self.documents.get(uri), self.reported.get(uri))
        else {
            return Vec::new();
        };
        if reported.version != document.version {
            return Vec::new();
        }
        let only = params.context.only.as_ref();
        let wants = |kind: &CodeActionKind| {
            only.is_none_or(|only| {
                only.iter().any(|o| {
                    kind.as_str() == o.as_str()
                        || kind.as_str().starts_with(&format!("{}.", o.as_str()))
                })
            })
        };
        let edit = |edits: Vec<TextEdit>| WorkspaceEdit {
            changes: Some(HashMap::from([(uri.clone(), edits)])),
            ..WorkspaceEdit::default()
        };
        let mut actions = Vec::new();
        if wants(&CodeActionKind::QUICKFIX) {
            for problem in &reported.problems {
                let diagnostic = diagnostic(document, problem);
                if !overlaps(diagnostic.range, params.range) {
                    continue;
                }
                // The fix, and each of the fixes to choose from, which none
                // is preferred over.
                let choices = problem.choices.iter().map(|fix| (fix, false));
                let fix = problem.fix.iter().map(|fix| (fix, true));
                for (fix, may_prefer) in fix.chain(choices) {
                    actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                        title: fix.title.clone(),
                        kind: Some(CodeActionKind::QUICKFIX),
                        diagnostics: Some(vec![diagnostic.clone()]),
                        edit: Some(edit(text_edits(document, fix))),
                        is_preferred: Some(may_prefer && fix.applicability == Applicability::Safe),
                        ..CodeAction::default()
                    }));
                }
            }
        }
        let fix_all = CodeActionKind::from(FIX_ALL);
        if wants(&fix_all) {
            let safe = (reported.problems.iter())
                .filter_map(|p| p.fix.as_ref())
                .filter(|f| f.applicability == Applicability::Safe);
            let (fixed, count) = usagi_core::fix::apply(&document.text, safe);
            if count > 0 {
                actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                    title: "Fix all safe usagi problems".to_string(),
                    kind: Some(fix_all),
                    edit: Some(edit(vec![TextEdit::new(document.full_range(), fixed)])),
                    ..CodeAction::default()
                }));
            }
        }
        actions
    }
}

fn diagnostic(document: &Document, problem: &ProgramError) -> Diagnostic {
    let span = problem.span.start..problem.span.end.max(problem.span.start);
    Diagnostic {
        range: document.range(span),
        severity: Some(match problem.severity {
            ProgramErrorSeverity::Error => DiagnosticSeverity::ERROR,
            ProgramErrorSeverity::Warning => DiagnosticSeverity::WARNING,
        }),
        code: problem
            .lint
            .map(|lint| NumberOrString::String(lint.code().to_string())),
        source: Some("usagi".to_string()),
        message: match problem.lint {
            Some(lint) => format!("{} ({})", problem.message, lint.name()),
            None => problem.message.clone(),
        },
        ..Diagnostic::default()
    }
}

fn text_edits(document: &Document, fix: &Fix) -> Vec<TextEdit> {
    (fix.edits.iter())
        .map(|edit| TextEdit::new(document.range(edit.range.clone()), edit.replacement.clone()))
        .collect()
}

fn overlaps(a: Range, b: Range) -> bool {
    a.start <= b.end && b.start <= a.end
}

/// A request's parameters, or the error response to send if they aren't
/// what the protocol says.
fn params<P: serde::de::DeserializeOwned>(request: Request) -> Result<P, Response> {
    serde_json::from_value(request.params).map_err(|e| {
        Response::new_err(
            request.id,
            ErrorCode::InvalidParams as i32,
            format!("invalid parameters for {}: {e}", request.method),
        )
    })
}

/// A notification's parameters. A notification can't be answered, so one
/// with parameters that aren't what the protocol says is ignored.
fn notification_params<P: serde::de::DeserializeOwned>(notification: Notification) -> Option<P> {
    serde_json::from_value(notification.params).ok()
}
