//! The server driven as an editor drives it, over an in-memory connection.

use std::collections::VecDeque;
use std::path::Path;
use std::thread::JoinHandle;
use std::time::Duration;

use lsp_server::{Connection, Message, Notification, Request, RequestId, Response};
use lsp_types::notification::{
    DidChangeTextDocument, DidChangeWatchedFiles, DidCloseTextDocument, DidOpenTextDocument, Exit,
    Initialized, Notification as _, PublishDiagnostics, ShowMessage,
};
use lsp_types::request::{CodeActionRequest, Formatting, Initialize, Request as _, Shutdown};
use lsp_types::{
    ClientCapabilities, CodeActionContext, CodeActionKind, CodeActionOrCommand, CodeActionParams,
    Diagnostic, DidChangeTextDocumentParams, DidChangeWatchedFilesParams,
    DidCloseTextDocumentParams, DidOpenTextDocumentParams, DocumentFormattingParams,
    FileChangeType, FileEvent, FormattingOptions, InitializeParams, NumberOrString, Position,
    PublishDiagnosticsParams, Range, ShowMessageParams, TextDocumentContentChangeEvent,
    TextDocumentIdentifier, TextDocumentItem, TextEdit, Uri, VersionedTextDocumentIdentifier,
    WorkspaceFolder,
};
use serde_json::Value;

use crate::uri_to_path;

const TIMEOUT: Duration = Duration::from_secs(60);

struct Client {
    connection: Connection,
    server: Option<JoinHandle<Result<(), String>>>,
    next_id: i32,
    /// Notifications received while waiting for a response, and the
    /// server's requests, as notifications.
    notifications: VecDeque<Notification>,
}

impl Client {
    fn start(folder: Option<&Path>) -> Client {
        Client::start_with(folder, ClientCapabilities::default())
    }

    fn start_with(folder: Option<&Path>, capabilities: ClientCapabilities) -> Client {
        let (server, connection) = Connection::memory();
        let server = std::thread::spawn(move || super::run(server));
        let mut client = Client {
            connection,
            server: Some(server),
            next_id: 0,
            notifications: VecDeque::new(),
        };
        let params = InitializeParams {
            capabilities,
            workspace_folders: folder.map(|path| {
                vec![WorkspaceFolder {
                    uri: uri(path),
                    name: "test".to_string(),
                }]
            }),
            ..InitializeParams::default()
        };
        let result = client.request(Initialize::METHOD, params).unwrap();
        assert_eq!(result["serverInfo"]["name"], "usagi");
        client.notify(Initialized::METHOD, serde_json::json!({}));
        client
    }

    fn request(&mut self, method: &str, params: impl serde::Serialize) -> Result<Value, i32> {
        self.next_id += 1;
        let id = RequestId::from(self.next_id);
        let request = Request::new(id.clone(), method.to_string(), params);
        self.connection.sender.send(request.into()).unwrap();
        loop {
            match self.receive() {
                Message::Response(Response {
                    id: got,
                    response_result,
                }) if got == id => return response_result.map_err(|e| e.code),
                Message::Notification(notification) => self.notifications.push_back(notification),
                Message::Request(request) => self.notifications.push_back(as_notification(request)),
                other => panic!("unexpected message: {other:?}"),
            }
        }
    }

    fn notify(&self, method: &str, params: impl serde::Serialize) {
        let notification = Notification::new(method.to_string(), params);
        self.connection.sender.send(notification.into()).unwrap();
    }

    fn receive(&self) -> Message {
        self.connection
            .receiver
            .recv_timeout(TIMEOUT)
            .expect("the server answers")
    }

    /// The next notification of `method`, skipping others.
    fn next(&mut self, method: &str) -> Value {
        loop {
            let notification = match self.notifications.pop_front() {
                Some(notification) => notification,
                None => match self.receive() {
                    Message::Notification(notification) => notification,
                    Message::Request(request) => as_notification(request),
                    other => panic!("unexpected message: {other:?}"),
                },
            };
            if notification.method == method {
                return notification.params;
            }
        }
    }

    fn diagnostics(&mut self) -> PublishDiagnosticsParams {
        serde_json::from_value(self.next(PublishDiagnostics::METHOD)).unwrap()
    }

    fn open(&self, uri: &Uri, text: &str) {
        let params = DidOpenTextDocumentParams {
            text_document: TextDocumentItem::new(
                uri.clone(),
                "unrealscript".to_string(),
                1,
                text.to_string(),
            ),
        };
        self.notify(DidOpenTextDocument::METHOD, params);
    }

    fn change(&self, uri: &Uri, version: i32, range: Range, text: &str) {
        let params = DidChangeTextDocumentParams {
            text_document: VersionedTextDocumentIdentifier::new(uri.clone(), version),
            content_changes: vec![TextDocumentContentChangeEvent {
                range: Some(range),
                range_length: None,
                text: text.to_string(),
            }],
        };
        self.notify(DidChangeTextDocument::METHOD, params);
    }

    fn code_actions(
        &mut self,
        uri: &Uri,
        range: Range,
        only: Option<&str>,
    ) -> Vec<CodeActionOrCommand> {
        let params = CodeActionParams {
            text_document: TextDocumentIdentifier::new(uri.clone()),
            range,
            context: CodeActionContext {
                only: only.map(|kind| vec![CodeActionKind::from(kind.to_string())]),
                ..CodeActionContext::default()
            },
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        };
        let result = self.request(CodeActionRequest::METHOD, params).unwrap();
        serde_json::from_value(result).unwrap()
    }

    fn format(&mut self, uri: &Uri) -> Option<Vec<TextEdit>> {
        let params = DocumentFormattingParams {
            text_document: TextDocumentIdentifier::new(uri.clone()),
            options: FormattingOptions::default(),
            work_done_progress_params: Default::default(),
        };
        let result = self.request(Formatting::METHOD, params).unwrap();
        serde_json::from_value(result).unwrap()
    }

    fn shutdown(mut self) {
        self.request(Shutdown::METHOD, ()).unwrap();
        self.notify(Exit::METHOD, ());
        let server = self.server.take().unwrap();
        assert_eq!(server.join().unwrap(), Ok(()));
    }
}

fn as_notification(request: Request) -> Notification {
    Notification::new(request.method, request.params)
}

/// A `file:` URI for `path`, as an editor writes one.
fn uri(path: &Path) -> Uri {
    let path = path.to_str().unwrap().replace('\\', "/");
    let path = if path.starts_with('/') {
        path
    } else {
        format!("/{path}")
    };
    let mut encoded = String::from("file://");
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~:".contains(&b) {
            encoded.push(b as char);
        } else {
            encoded.push_str(&format!("%{b:02X}"));
        }
    }
    encoded.parse().unwrap()
}

fn range(start: (u32, u32), end: (u32, u32)) -> Range {
    Range::new(Position::new(start.0, start.1), Position::new(end.0, end.1))
}

fn code(diagnostic: &Diagnostic) -> Option<&str> {
    match &diagnostic.code {
        Some(NumberOrString::String(code)) => Some(code),
        _ => None,
    }
}

const REDUNDANT_SELF: &str =
    "class Foo extends Actor;\n\nfunction F()\n{\n    Self.Health = 1;\n}\n";

#[test]
fn reports_lints_and_offers_their_fixes() {
    let dir = tempfile::tempdir().unwrap();
    let foo = uri(&dir.path().join("Foo.uc"));
    let mut client = Client::start(None);
    client.open(&foo, REDUNDANT_SELF);
    let published = client.diagnostics();
    assert_eq!(published.uri, foo);
    assert_eq!(published.version, Some(1));
    let [diagnostic] = published.diagnostics.as_slice() else {
        panic!("{:?}", published.diagnostics);
    };
    assert_eq!(code(diagnostic), Some("R012"));
    assert_eq!(diagnostic.source.as_deref(), Some("usagi"));
    assert_eq!(diagnostic.range.start.line, 4);

    let actions = client.code_actions(&foo, diagnostic.range, None);
    let titles: Vec<_> = actions
        .iter()
        .map(|a| match a {
            CodeActionOrCommand::CodeAction(a) => (a.kind.clone().unwrap(), a.is_preferred),
            CodeActionOrCommand::Command(_) => panic!("a command"),
        })
        .collect();
    assert_eq!(
        titles,
        vec![
            (CodeActionKind::QUICKFIX, Some(true)),
            (CodeActionKind::from(super::server::FIX_ALL), None),
        ]
    );
    let CodeActionOrCommand::CodeAction(fix_all) = &actions[1] else {
        unreachable!()
    };
    let edits = &fix_all.edit.as_ref().unwrap().changes.as_ref().unwrap()[&foo];
    assert!(edits[0].new_text.contains("    Health = 1;"), "{edits:?}");

    // Nothing away from the problem but the file-wide action, and only the
    // kinds asked for.
    let elsewhere = client.code_actions(&foo, range((0, 0), (0, 1)), None);
    assert_eq!(elsewhere.len(), 1);
    let only = client.code_actions(&foo, diagnostic.range, Some("quickfix"));
    assert_eq!(only.len(), 1);
    let only = client.code_actions(&foo, diagnostic.range, Some("source.fixAll"));
    assert_eq!(only.len(), 1);
    client.shutdown();
}

#[test]
fn a_syntax_error_follows_the_edits() {
    let dir = tempfile::tempdir().unwrap();
    let foo = uri(&dir.path().join("Foo.uc"));
    let mut client = Client::start(None);
    client.open(&foo, "class Foo extends Actor;\nvar int X\nvar int Y;\n");
    let published = client.diagnostics();
    let [diagnostic] = published.diagnostics.as_slice() else {
        panic!("{:?}", published.diagnostics);
    };
    assert_eq!(diagnostic.range, range((1, 8), (1, 9)));
    assert_eq!(code(diagnostic), None);

    // A change waits for the pause after it; until it's parsed, the fixes
    // found before don't apply.
    client.change(&foo, 2, range((1, 9), (1, 9)), ";");
    assert!(
        client
            .code_actions(&foo, range((0, 0), (9, 0)), None)
            .is_empty()
    );
    let published = client.diagnostics();
    assert_eq!(published.version, Some(2));
    assert!(published.diagnostics.is_empty());

    client.notify(
        DidCloseTextDocument::METHOD,
        DidCloseTextDocumentParams {
            text_document: TextDocumentIdentifier::new(foo.clone()),
        },
    );
    let published = client.diagnostics();
    assert_eq!((published.version, published.diagnostics.len()), (None, 0));
    // A closed document has nothing to format or fix.
    assert_eq!(client.format(&foo), None);
    assert!(
        client
            .code_actions(&foo, range((0, 0), (0, 0)), None)
            .is_empty()
    );
    client.shutdown();
}

#[test]
fn formats_documents() {
    let dir = tempfile::tempdir().unwrap();
    let foo = uri(&dir.path().join("Foo.uc"));
    let mut client = Client::start(None);
    client.open(&foo, "class Foo extends Actor;\nvar   int X;\n");
    let edits = client.format(&foo).unwrap();
    assert_eq!(edits.len(), 1);
    assert_eq!(
        edits[0].new_text,
        "class Foo extends Actor;\n\nvar int X;\n"
    );
    assert_eq!(edits[0].range, range((0, 0), (2, 0)));

    // Formatted already: no edits.
    let formatted = edits[0].new_text.clone();
    client.change(&foo, 2, range((0, 0), (2, 0)), &formatted);
    assert_eq!(client.format(&foo), Some(Vec::new()));

    // A file that doesn't parse isn't formatted.
    client.change(&foo, 3, range((0, 0), (0, 0)), "}");
    assert_eq!(client.format(&foo), None);
    client.shutdown();
}

#[test]
fn reads_the_configuration_and_follows_its_changes() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("usagi.toml");
    std::fs::write(&config, "[lint]\nignore = [\"R012\"]\n").unwrap();
    // An unsaved document takes the workspace folder's configuration.
    let untitled: Uri = "untitled:Untitled-1".parse().unwrap();
    let mut client = Client::start(Some(dir.path()));
    client.open(&untitled, REDUNDANT_SELF);
    assert!(client.diagnostics().diagnostics.is_empty());

    std::fs::write(&config, "[lint]\nignore = []\n").unwrap();
    let params = DidChangeWatchedFilesParams {
        changes: vec![FileEvent::new(uri(&config), FileChangeType::CHANGED)],
    };
    client.notify(DidChangeWatchedFiles::METHOD, params);
    assert_eq!(client.diagnostics().diagnostics.len(), 1);

    // A configuration that can't be read is reported, and the defaults
    // stand in for it.
    std::fs::write(&config, "[lint]\nignore = [\"NOPE\"]\n").unwrap();
    client.notify(
        DidChangeWatchedFiles::METHOD,
        DidChangeWatchedFilesParams { changes: vec![] },
    );
    let message: ShowMessageParams =
        serde_json::from_value(client.next(ShowMessage::METHOD)).unwrap();
    assert!(message.message.contains("NOPE"), "{}", message.message);
    assert_eq!(client.diagnostics().diagnostics.len(), 1);
    client.shutdown();
}

#[test]
fn answers_unknown_and_malformed_requests() {
    let mut client = Client::start(None);
    assert_eq!(
        client.request("textDocument/codeLens", serde_json::json!({})),
        Err(lsp_server::ErrorCode::MethodNotFound as i32)
    );
    assert_eq!(
        client.request(Formatting::METHOD, serde_json::json!({})),
        Err(lsp_server::ErrorCode::InvalidParams as i32)
    );
    assert_eq!(
        client.request(CodeActionRequest::METHOD, serde_json::json!({})),
        Err(lsp_server::ErrorCode::InvalidParams as i32)
    );
    assert_eq!(
        client.request("completionItem/resolve", serde_json::json!({})),
        Err(lsp_server::ErrorCode::InvalidParams as i32)
    );
    // A malformed notification is ignored.
    client.notify(DidOpenTextDocument::METHOD, serde_json::json!({}));
    client.notify("$/unknown", serde_json::json!({}));
    client.shutdown();
}

#[test]
fn file_uris_are_paths() {
    let path = |s: &str| uri_to_path(&s.parse().unwrap());
    assert_eq!(path("file:///a/b%20c.uc"), Some("/a/b c.uc".into()));
    assert_eq!(path("file://host/a"), Some("/a".into()));
    assert_eq!(path("untitled:Untitled-1"), None);
    // Not UTF-8.
    assert_eq!(path("file:///a%FF"), None);
    let drive = path("file:///C:/Game/A.uc").unwrap();
    if cfg!(windows) {
        assert_eq!(drive, Path::new("C:/Game/A.uc"));
    } else {
        assert_eq!(drive, Path::new("/C:/Game/A.uc"));
    }
}

#[test]
fn highlights_documents_and_asks_for_more_once_parsed() {
    use lsp_types::request::SemanticTokensFullRequest;
    use lsp_types::{
        SemanticTokens, SemanticTokensParams, SemanticTokensWorkspaceClientCapabilities,
        WorkspaceClientCapabilities,
    };

    let dir = tempfile::tempdir().unwrap();
    let foo = uri(&dir.path().join("Foo.uc"));
    let capabilities = ClientCapabilities {
        workspace: Some(WorkspaceClientCapabilities {
            semantic_tokens: Some(SemanticTokensWorkspaceClientCapabilities {
                refresh_support: Some(true),
            }),
            ..WorkspaceClientCapabilities::default()
        }),
        ..ClientCapabilities::default()
    };
    let mut client = Client::start_with(None, capabilities);
    let highlight = |client: &mut Client, uri: &Uri| -> Option<SemanticTokens> {
        let params = SemanticTokensParams {
            text_document: TextDocumentIdentifier::new(uri.clone()),
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        };
        serde_json::from_value(
            client
                .request(SemanticTokensFullRequest::METHOD, params)
                .unwrap(),
        )
        .unwrap()
    };
    client.open(&foo, REDUNDANT_SELF);
    client.next("workspace/semanticTokens/refresh");
    // Once parsed, `F` is coloured as a function and `Health` as a property
    // (see `semantic::legend`).
    let types: Vec<u32> = (highlight(&mut client, &foo).unwrap().data.iter())
        .map(|t| t.token_type)
        .collect();
    use crate::semantic::Kind;
    assert!(
        types.contains(&(Kind::Function as u32)) && types.contains(&(Kind::Property as u32)),
        "{types:?}"
    );
    // A document that isn't open has none.
    let other = uri(&dir.path().join("Bar.uc"));
    assert_eq!(highlight(&mut client, &other), None);
    client.shutdown();
}

#[test]
fn completes_objects_paths_from_the_games_packages() {
    use lsp_types::request::Completion;
    use lsp_types::{
        CompletionItemKind, CompletionList, CompletionParams, CompletionTextEdit,
        TextDocumentPositionParams,
    };

    let game = crate::library::tests::game();
    let foo = uri(&game.path().join("Classes").join("Foo.uc"));
    let elsewhere = tempfile::tempdir().unwrap();
    let bar = uri(&elsewhere.path().join("Bar.uc"));
    let untitled: Uri = "untitled:Untitled-1".parse().unwrap();
    let mut client = Client::start(None);
    let complete =
        |client: &mut Client, uri: &Uri, line: u32, character: u32| -> Option<CompletionList> {
            let params = CompletionParams {
                text_document_position: TextDocumentPositionParams::new(
                    TextDocumentIdentifier::new(uri.clone()),
                    Position::new(line, character),
                ),
                work_done_progress_params: Default::default(),
                partial_result_params: Default::default(),
                context: None,
            };
            serde_json::from_value(client.request(Completion::METHOD, params).unwrap()).unwrap()
        };
    let text = "X = Texture'MyTex.Wa';\nY = 1.5;\n";
    for uri in [&foo, &bar, &untitled] {
        client.open(uri, text);
    }

    let list = complete(&mut client, &foo, 0, 20).unwrap();
    assert!(!list.is_incomplete);
    let labels: Vec<_> = list
        .items
        .iter()
        .map(|i| (i.label.as_str(), i.kind))
        .collect();
    // What's typed (`Wa`) leaves the group, and not `Sky`.
    assert_eq!(labels, vec![("Walls", Some(CompletionItemKind::FOLDER))]);
    let walls = &list.items[0];
    assert_eq!(walls.commit_characters, Some(vec![".".to_string()]));
    let Some(CompletionTextEdit::Edit(edit)) = &walls.text_edit else {
        panic!("{walls:?}");
    };
    // The segment being typed, all of it.
    assert_eq!(edit.range, range((0, 18), (0, 20)));
    assert_eq!(edit.new_text, "Walls");
    // Classes, for `class'...'`.
    client.change(&foo, 2, range((0, 4), (0, 18)), "class'Engine.");
    let list = complete(&mut client, &foo, 0, 17).unwrap();
    assert_eq!(list.items[0].kind, Some(CompletionItemKind::CLASS));

    // Nowhere near an object's path.
    assert_eq!(complete(&mut client, &foo, 1, 6), None);
    // Outside a game, or not a file: why there's nothing, changing nothing.
    for uri in [&bar, &untitled] {
        let list = complete(&mut client, uri, 0, 20).unwrap();
        let [item] = list.items.as_slice() else {
            panic!("{list:?}")
        };
        assert!(item.label.contains("game"), "{}", item.label);
        let Some(CompletionTextEdit::Edit(edit)) = &item.text_edit else {
            panic!("{item:?}");
        };
        assert_eq!(edit.new_text, "Wa");
    }
    // A document that isn't open.
    let other = uri(&elsewhere.path().join("Other.uc"));
    assert_eq!(complete(&mut client, &other, 0, 0), None);
    client.shutdown();
}

#[test]
fn completion_starts_over_when_reading_a_package_fails() {
    use lsp_types::request::Completion;
    use lsp_types::{
        CompletionItemKind, CompletionList, CompletionParams, TextDocumentPositionParams,
    };

    let game = crate::library::tests::game();
    let foo = uri(&game.path().join("Classes").join("Foo.uc"));
    let mut client = Client::start(None);
    let complete = |client: &mut Client, text: &str, version: i32| -> CompletionList {
        let end = text.len() as u32;
        client.change(&foo, version, range((0, 0), (0, 99)), text);
        let params = CompletionParams {
            text_document_position: TextDocumentPositionParams::new(
                TextDocumentIdentifier::new(foo.clone()),
                Position::new(0, end),
            ),
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
            context: None,
        };
        serde_json::from_value(client.request(Completion::METHOD, params).unwrap()).unwrap()
    };
    client.open(&foo, "");
    let kinds = |list: &CompletionList| list.items.iter().map(|i| i.kind).collect::<Vec<_>>();
    let list = complete(&mut client, "X = Texture'", 2);
    assert_eq!(kinds(&list), vec![Some(CompletionItemKind::MODULE); 3]);
    // `Engine`'s tables are read, but not its classes yet.
    let list = complete(&mut client, "X = class'Engine.", 3);
    assert_eq!(list.items.len(), 4);

    // `Engine.u` changes, keeping its time, so the library takes it to be
    // the same, until reading a class's data finds otherwise.
    let engine = game.path().join("System").join("Engine.u");
    let time = std::fs::metadata(&engine).unwrap().modified().unwrap();
    let mut b = crate::common::builder::Builder::new();
    b.class("Other", 0, 0, Vec::new());
    b.write(&game.path().join("System"), "Engine.u");
    std::fs::File::options()
        .write(true)
        .open(&engine)
        .unwrap()
        .set_modified(time)
        .unwrap();
    let list = complete(&mut client, "X = Texture'MyTex.", 4);
    assert!(list.items[0].label.contains("failed"), "{list:?}");
    // It starts over, and reads the package as it is now: `Texture` is gone,
    // so its objects match only their own class.
    let list = complete(&mut client, "X = Texture'MyTex.", 5);
    let labels: Vec<_> = list
        .items
        .iter()
        .map(|i| {
            (
                i.label.as_str(),
                i.kind,
                i.label_details
                    .as_ref()
                    .and_then(|d| d.description.as_deref()),
            )
        })
        .collect();
    assert_eq!(
        labels,
        vec![
            ("Old", Some(CompletionItemKind::FOLDER), None),
            ("Walls", Some(CompletionItemKind::FOLDER), None),
            ("Brick", Some(CompletionItemKind::VALUE), Some("Old")),
            ("Brick", Some(CompletionItemKind::VALUE), Some("Walls")),
            (
                "Crack",
                Some(CompletionItemKind::VALUE),
                Some("Walls.Cracked")
            ),
            ("Sky", Some(CompletionItemKind::VALUE), None),
            ("Stone", Some(CompletionItemKind::VALUE), Some("Walls")),
        ]
    );
    // A name two objects have inserts its group, and sorts by it.
    let inserted: Vec<_> = (list.items.iter())
        .map(|i| match &i.text_edit {
            Some(lsp_types::CompletionTextEdit::Edit(edit)) => edit.new_text.as_str(),
            _ => panic!("{i:?}"),
        })
        .collect();
    assert_eq!(inserted[2..5], ["Old.Brick", "Walls.Brick", "Crack"]);
    let sorted: Vec<_> = list
        .items
        .iter()
        .map(|i| i.sort_text.clone().unwrap())
        .collect();
    let mut resorted = sorted.clone();
    resorted.sort();
    assert_eq!(sorted, resorted);
    client.shutdown();
}

#[test]
fn problems_stay_where_their_text_is_while_the_text_doesnt_parse() {
    let dir = tempfile::tempdir().unwrap();
    let foo = uri(&dir.path().join("Foo.uc"));
    let mut client = Client::start(None);
    client.open(&foo, REDUNDANT_SELF);
    let published = client.diagnostics();
    assert_eq!(code(&published.diagnostics[0]), Some("R012"));
    assert_eq!(published.diagnostics[0].range.start.line, 4);

    // Two lines before it, one of them broken: the syntax error, and the
    // lint two lines down, with no fix until the text parses again.
    client.change(&foo, 2, range((1, 0), (1, 0)), "var int\nX\n");
    let published = client.diagnostics();
    let found: Vec<_> = (published.diagnostics.iter())
        .map(|d| (code(d), d.range.start.line))
        .collect();
    assert_eq!(found, vec![(None, 2), (Some("R012"), 6)]);
    let actions = client.code_actions(&foo, published.diagnostics[1].range, None);
    assert!(actions.is_empty(), "{actions:?}");

    // An edit to its text drops it.
    client.change(&foo, 3, range((6, 4), (6, 8)), "Me");
    let published = client.diagnostics();
    assert_eq!(
        published.diagnostics.len(),
        1,
        "{:?}",
        published.diagnostics
    );

    // Once it parses, the problems are the new tree's.
    client.change(&foo, 4, range((1, 0), (3, 0)), "");
    let published = client.diagnostics();
    let found: Vec<_> = published.diagnostics.iter().map(code).collect();
    assert!(!found.contains(&None), "{:?}", published.diagnostics);
    client.shutdown();
}

#[test]
fn hover_definition_and_references_from_the_last_tree() {
    use lsp_types::request::{GotoDefinition, HoverRequest, References};
    use lsp_types::{
        GotoDefinitionParams, HoverParams, ReferenceContext, ReferenceParams,
        TextDocumentPositionParams,
    };

    let dir = tempfile::tempdir().unwrap();
    let foo = uri(&dir.path().join("Foo.uc"));
    let mut client = Client::start(None);
    // Nothing before the document is open.
    let here = |line, column| {
        TextDocumentPositionParams::new(
            TextDocumentIdentifier::new(foo.clone()),
            Position::new(line, column),
        )
    };
    let definition = |client: &mut Client, line, column| {
        let params = GotoDefinitionParams {
            text_document_position_params: here(line, column),
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        };
        let found = client.request(GotoDefinition::METHOD, params).unwrap();
        serde_json::from_value::<Option<lsp_types::Location>>(found)
            .unwrap()
            .map(|l| l.range)
    };
    assert_eq!(definition(&mut client, 0, 0), None);

    client.open(
        &foo,
        "class Foo extends Actor;\n// Hurt.\nvar int Pain;\n\nfunction F()\n{\n    Pain = 1;\n}\n",
    );
    client.diagnostics();
    assert_eq!(definition(&mut client, 6, 5), Some(range((2, 8), (2, 12))));

    let params = HoverParams {
        text_document_position_params: here(6, 5),
        work_done_progress_params: Default::default(),
    };
    let hover = client.request(HoverRequest::METHOD, params).unwrap();
    let hover: lsp_types::Hover = serde_json::from_value(hover).unwrap();
    let lsp_types::HoverContents::Markup(markup) = hover.contents else {
        panic!("{hover:?}");
    };
    assert!(markup.value.contains("var int Pain;") && markup.value.contains("Hurt."));
    assert_eq!(hover.range, Some(range((6, 4), (6, 8))));

    let params = ReferenceParams {
        text_document_position: here(2, 9),
        work_done_progress_params: Default::default(),
        partial_result_params: Default::default(),
        context: ReferenceContext {
            include_declaration: true,
        },
    };
    let found = client.request(References::METHOD, params).unwrap();
    let found: Vec<lsp_types::Location> = serde_json::from_value(found).unwrap();
    let ranges: Vec<_> = found.iter().map(|l| l.range).collect();
    assert_eq!(ranges, vec![range((2, 8), (2, 12)), range((6, 4), (6, 8))]);

    // Broken by a line inserted above: the last tree still answers, moved.
    client.change(&foo, 2, range((1, 0), (1, 0)), "var int\n");
    client.diagnostics();
    assert_eq!(definition(&mut client, 7, 5), Some(range((3, 8), (3, 12))));
    client.shutdown();
}

#[test]
fn paths_as_uris() {
    let uri = crate::path_to_uri(Path::new("/game/My Mod/Classes/Foo.uc")).unwrap();
    assert_eq!(uri.as_str(), "file:///game/My%20Mod/Classes/Foo.uc");
    assert_eq!(
        crate::uri_to_path(&uri).unwrap(),
        Path::new("/game/My Mod/Classes/Foo.uc")
    );
    // A Windows path, with its drive.
    let uri = crate::path_to_uri(Path::new("C:\\Game\\Foo.uc")).unwrap();
    assert_eq!(uri.as_str(), "file:///C:/Game/Foo.uc");
}

#[test]
fn hover_and_definition_through_the_projects_source() {
    use lsp_types::request::{GotoDefinition, HoverRequest};
    use lsp_types::{GotoDefinitionParams, HoverParams, TextDocumentPositionParams};

    let game = tempfile::tempdir().unwrap();
    let root = game.path();
    std::fs::create_dir_all(root.join("System")).unwrap();
    std::fs::write(root.join("System").join("Default.ini"), "[Core.System]\r\n").unwrap();
    let classes = root.join("Engine").join("Classes");
    std::fs::create_dir_all(&classes).unwrap();
    std::fs::write(
        classes.join("Pawn.uc"),
        "class Pawn extends Object;\n// How well.\nvar int Health;\nstruct Hurt { var int Depth; };\nvar Hurt Wound;\n",
    )
    .unwrap();
    let foo = uri(&root.join("Mine").join("Classes").join("Foo.uc"));
    let mut client = Client::start(None);
    let here = |line, column| {
        TextDocumentPositionParams::new(
            TextDocumentIdentifier::new(foo.clone()),
            Position::new(line, column),
        )
    };
    let definition = |client: &mut Client, line, column| {
        let params = GotoDefinitionParams {
            text_document_position_params: here(line, column),
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        };
        let found = client.request(GotoDefinition::METHOD, params).unwrap();
        serde_json::from_value::<Option<lsp_types::Location>>(found).unwrap()
    };
    let hover = |client: &mut Client, line, column| {
        let params = HoverParams {
            text_document_position_params: here(line, column),
            work_done_progress_params: Default::default(),
        };
        let found = client.request(HoverRequest::METHOD, params).unwrap();
        serde_json::from_value::<Option<lsp_types::Hover>>(found).unwrap()
    };
    // Before it's open, nothing.
    assert_eq!(hover(&mut client, 0, 0), None);

    client.open(
        &foo,
        "class Foo extends Pawn;\nvar int Own;\nfunction F(Foo Other)\n{\n    Health = 1;\n    Other.Own = 2;\n    Nope = 3;\n}\nvar Pawn.Hurt H;\n",
    );
    client.diagnostics();
    let pawn = uri(&classes.join("Pawn.uc"));
    // An inherited name.
    let found = definition(&mut client, 4, 6).unwrap();
    assert_eq!(
        (found.uri, found.range),
        (pawn.clone(), range((2, 8), (2, 14)))
    );
    let found = hover(&mut client, 4, 6).unwrap();
    let lsp_types::HoverContents::Markup(markup) = found.contents else {
        panic!("{found:?}");
    };
    assert!(
        markup.value.contains("*variable in Pawn*"),
        "{}",
        markup.value
    );
    assert_eq!(found.range, Some(range((4, 4), (4, 10))));
    // A class's name.
    let found = definition(&mut client, 0, 20).unwrap();
    assert_eq!((found.uri, found.range), (pawn, range((0, 6), (0, 10))));
    // Another object's member, declared in this file.
    let found = definition(&mut client, 5, 11).unwrap();
    assert_eq!(
        (found.uri, found.range),
        (foo.clone(), range((1, 8), (1, 11)))
    );
    // A struct named with its class.
    let found = definition(&mut client, 8, 10).unwrap();
    assert_eq!(found.range, range((3, 7), (3, 11)));
    // A property assigned in `defaultproperties` that a parent declares.
    client.change(
        &foo,
        2,
        range((9, 0), (9, 0)),
        "defaultproperties\n{\n    Health=5\n    Wound=(Depth=3)\n    Begin Object Class=Pawn Name=P\n        Health=4\n        Wound=(Depth=1)\n    End Object\n}\n",
    );
    // Past what was published for the text before.
    while client.diagnostics().version != Some(2) {}
    let found = definition(&mut client, 11, 5).unwrap();
    assert_eq!(found.range, range((2, 8), (2, 14)));
    let found = hover(&mut client, 11, 5).unwrap();
    assert_eq!(found.range, Some(range((11, 4), (11, 10))));
    // Inside a struct's value, and in a `Begin Object` block, of its class.
    let depth = range((3, 22), (3, 27));
    assert_eq!(definition(&mut client, 12, 12).unwrap().range, depth);
    assert_eq!(definition(&mut client, 15, 17).unwrap().range, depth);
    assert_eq!(
        definition(&mut client, 14, 9).unwrap().range,
        range((2, 8), (2, 14))
    );
    assert_eq!(
        definition(&mut client, 15, 9).unwrap().range,
        range((4, 9), (4, 14))
    );
    let found = hover(&mut client, 12, 12).unwrap();
    assert_eq!(found.range, Some(range((12, 11), (12, 16))));
    // Class literals, closed or not, with a package or not; not another
    // object's path. They need no tree.
    client.change(&foo, 3, range((18, 0), (18, 0)), "var class C = class'Engine.Pawn'; var Object O = Texture'Pawn';\nvar class D = Class 'Pawn\n");
    let found = definition(&mut client, 18, 28).unwrap();
    assert_eq!(found.range, range((0, 6), (0, 10)));
    let found = hover(&mut client, 19, 22).unwrap();
    assert_eq!(found.range, Some(range((19, 21), (19, 25))));
    assert_eq!(definition(&mut client, 18, 58), None);
    // A name found nowhere, a keyword, and no word.
    assert_eq!(definition(&mut client, 6, 5), None);
    assert_eq!(definition(&mut client, 2, 2), None);
    assert_eq!(hover(&mut client, 3, 0), None);
    client.shutdown();
}

#[test]
fn renames_locals_and_arguments() {
    use lsp_types::request::{PrepareRenameRequest, Rename};
    use lsp_types::{
        PrepareRenameResponse, RenameParams, TextDocumentPositionParams, WorkspaceEdit,
    };

    let foo = uri(&std::env::temp_dir()
        .join("Mine")
        .join("Classes")
        .join("Foo.uc"));
    let mut client = Client::start(None);
    client.open(
        &foo,
        "class Foo extends Actor;\nvar int Pain;\nfunction F(int Amount)\n{\n    local int Left;\n    Left = Pain - Amount;\n    Pain = Left;\n}\n",
    );
    client.diagnostics();
    let position = |line, column| {
        TextDocumentPositionParams::new(
            TextDocumentIdentifier::new(foo.clone()),
            Position::new(line, column),
        )
    };
    let prepare = |client: &mut Client, line, column| {
        let found = client.request(PrepareRenameRequest::METHOD, position(line, column))?;
        Ok::<_, i32>(serde_json::from_value::<Option<PrepareRenameResponse>>(found).unwrap())
    };
    let rename = |client: &mut Client, line, column, new: &str| {
        let params = RenameParams {
            text_document_position: position(line, column),
            new_name: new.to_string(),
            work_done_progress_params: Default::default(),
        };
        let found = client.request(Rename::METHOD, params)?;
        Ok::<_, i32>(serde_json::from_value::<Option<WorkspaceEdit>>(found).unwrap())
    };

    // The name, and the text to start from.
    let found = prepare(&mut client, 5, 5).unwrap().unwrap();
    assert_eq!(
        found,
        PrepareRenameResponse::RangeWithPlaceholder {
            range: range((5, 4), (5, 8)),
            placeholder: "Left".into()
        }
    );
    // Every use, in the declaration and in the code.
    let edit = rename(&mut client, 5, 5, "Remaining").unwrap().unwrap();
    let edits = &edit.changes.unwrap()[&foo];
    let ranges: Vec<_> = edits.iter().map(|e| e.range).collect();
    assert_eq!(
        ranges,
        [
            range((4, 14), (4, 18)),
            range((5, 4), (5, 8)),
            range((6, 11), (6, 15))
        ]
    );
    assert!(edits.iter().all(|e| e.new_text == "Remaining"));
    let edit = rename(&mut client, 2, 19, "Dose").unwrap().unwrap();
    assert_eq!(edit.changes.unwrap()[&foo].len(), 2);
    // What's refused is an error, with a reason, not an empty edit.
    let failed = lsp_server::ErrorCode::RequestFailed as i32;
    assert_eq!(rename(&mut client, 5, 5, "Pain").unwrap_err(), failed);
    assert_eq!(rename(&mut client, 5, 5, "local").unwrap_err(), failed);
    assert_eq!(prepare(&mut client, 1, 9).unwrap_err(), failed);
    assert_eq!(prepare(&mut client, 0, 0).unwrap_err(), failed);
    client.shutdown();
}

#[test]
fn renames_members_across_files() {
    use lsp_types::request::{PrepareRenameRequest, Rename};
    use lsp_types::{
        PrepareRenameResponse, RenameParams, TextDocumentPositionParams, WorkspaceEdit,
    };

    let game = tempfile::tempdir().unwrap();
    let root = game.path();
    std::fs::create_dir_all(root.join("System")).unwrap();
    std::fs::write(
        root.join("System").join("Default.ini"),
        "[Core.System]\r\nPaths=../System/*.u\r\n",
    )
    .unwrap();
    let core = root.join("Core").join("Classes");
    std::fs::create_dir_all(&core).unwrap();
    std::fs::write(core.join("Object.uc"), "class Object;\nvar int Flags;\n").unwrap();
    let mine = root.join("Mine").join("Classes");
    std::fs::create_dir_all(&mine).unwrap();
    let base = "class Base extends Object;\nvar int Stock;\nfunction Sell() {}\n";
    std::fs::write(mine.join("Base.uc"), base).unwrap();
    let text = "class Foo extends Base;\nfunction F() { Stock = Flags; Sell(); }\n";
    std::fs::write(mine.join("Foo.uc"), text).unwrap();
    let foo = uri(&mine.join("Foo.uc"));
    let base_uri = uri(&mine.join("Base.uc"));

    let position = |line, column| {
        TextDocumentPositionParams::new(
            TextDocumentIdentifier::new(foo.clone()),
            Position::new(line, column),
        )
    };
    let prepare = |client: &mut Client, line, column| {
        let found = client.request(PrepareRenameRequest::METHOD, position(line, column))?;
        Ok::<_, i32>(serde_json::from_value::<Option<PrepareRenameResponse>>(found).unwrap())
    };
    let rename = |client: &mut Client, line, column, new: &str| {
        let params = RenameParams {
            text_document_position: position(line, column),
            new_name: new.to_string(),
            work_done_progress_params: Default::default(),
        };
        let found = client.request(Rename::METHOD, params)?;
        Ok::<_, i32>(serde_json::from_value::<Option<WorkspaceEdit>>(found).unwrap())
    };
    let failed = lsp_server::ErrorCode::RequestFailed as i32;

    let mut client = Client::start(Some(root));
    client.open(&foo, text);
    client.diagnostics();
    // An inherited variable, used here and declared in another file.
    assert_eq!(
        prepare(&mut client, 1, 16).unwrap().unwrap(),
        PrepareRenameResponse::RangeWithPlaceholder {
            range: range((1, 15), (1, 20)),
            placeholder: "Stock".into()
        }
    );
    let edit = rename(&mut client, 1, 16, "Goods").unwrap().unwrap();
    let changes = edit.changes.unwrap();
    assert_eq!(changes.len(), 2);
    assert_eq!(
        changes[&foo].iter().map(|e| e.range).collect::<Vec<_>>(),
        [range((1, 15), (1, 20))]
    );
    assert_eq!(
        changes[&base_uri]
            .iter()
            .map(|e| e.range)
            .collect::<Vec<_>>(),
        [range((1, 8), (1, 13))]
    );
    assert!(changes.values().flatten().all(|e| e.new_text == "Goods"));
    // A function, from a call.
    let edit = rename(&mut client, 1, 31, "Buy").unwrap().unwrap();
    assert_eq!(edit.changes.unwrap().len(), 2);
    // Refused: a name that's taken, the engine's own source's name (outside
    // the workspace when only `Mine` is), nothing, and a file that has changes
    // elsewhere.
    assert_eq!(rename(&mut client, 1, 16, "Sell").unwrap_err(), failed);
    assert_eq!(rename(&mut client, 1, 16, "int").unwrap_err(), failed);
    assert_eq!(prepare(&mut client, 0, 0).unwrap_err(), failed);
    client.open(
        &base_uri,
        "class Base extends Object;\nvar int Stock, More;\nfunction Sell() {}\n",
    );
    client.diagnostics();
    assert_eq!(rename(&mut client, 1, 16, "Goods").unwrap_err(), failed);
    client.shutdown();

    let mut client = Client::start(Some(&root.join("Mine")));
    client.open(&foo, text);
    client.diagnostics();
    assert_eq!(rename(&mut client, 1, 24, "Marks").unwrap_err(), failed);
    assert_eq!(prepare(&mut client, 1, 24).unwrap_err(), failed);
    client.shutdown();
}

#[test]
fn renames_a_class_and_its_file() {
    use lsp_types::request::Rename;
    use lsp_types::{
        ClientCapabilities, DocumentChangeOperation, DocumentChanges, RenameParams,
        ResourceOperationKind, TextDocumentPositionParams, WorkspaceClientCapabilities,
        WorkspaceEdit, WorkspaceEditClientCapabilities,
    };

    let game = tempfile::tempdir().unwrap();
    let root = game.path();
    std::fs::create_dir_all(root.join("System")).unwrap();
    std::fs::write(
        root.join("System").join("Default.ini"),
        "[Core.System]\r\nPaths=../System/*.u\r\n",
    )
    .unwrap();
    let core = root.join("Core").join("Classes");
    std::fs::create_dir_all(&core).unwrap();
    std::fs::write(core.join("Object.uc"), "class Object;\n").unwrap();
    let mine = root.join("Mine").join("Classes");
    std::fs::create_dir_all(&mine).unwrap();
    std::fs::write(mine.join("Base.uc"), "class Base extends Object;\n").unwrap();
    let text = "class Foo extends Base;\nvar Base Other;\nfunction F() { Other = Base(Self); }\n";
    std::fs::write(mine.join("Foo.uc"), text).unwrap();
    let foo = uri(&mine.join("Foo.uc"));
    let rename = |client: &mut Client, line, column, new: &str| {
        let params = RenameParams {
            text_document_position: TextDocumentPositionParams::new(
                TextDocumentIdentifier::new(foo.clone()),
                Position::new(line, column),
            ),
            new_name: new.to_string(),
            work_done_progress_params: Default::default(),
        };
        let found = client.request(Rename::METHOD, params)?;
        Ok::<_, i32>(serde_json::from_value::<WorkspaceEdit>(found).unwrap())
    };

    // Without file operations, the editor can't follow the file.
    let mut client = Client::start(Some(root));
    client.open(&foo, text);
    client.diagnostics();
    assert!(rename(&mut client, 1, 6, "Root").is_err());
    client.shutdown();

    let capabilities = ClientCapabilities {
        workspace: Some(WorkspaceClientCapabilities {
            workspace_edit: Some(WorkspaceEditClientCapabilities {
                document_changes: Some(true),
                resource_operations: Some(vec![ResourceOperationKind::Rename]),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut client = Client::start_with(Some(root), capabilities);
    client.open(&foo, text);
    client.diagnostics();
    // From a use of the class: its own file's edits, then the file.
    let edit = rename(&mut client, 1, 6, "Root").unwrap();
    let Some(DocumentChanges::Operations(operations)) = edit.document_changes else {
        panic!("{edit:?}");
    };
    let base_uri = uri(&mine.join("Base.uc"));
    let root_uri = uri(&mine.join("Root.uc"));
    let mut edited = 0;
    for operation in &operations[..operations.len() - 1] {
        let DocumentChangeOperation::Edit(edit) = operation else {
            panic!("{operation:?}");
        };
        edited += edit.edits.len();
    }
    // The class's own name, a parent, a type and a cast.
    assert_eq!(edited, 4);
    let DocumentChangeOperation::Op(lsp_types::ResourceOp::Rename(file)) =
        operations.last().unwrap()
    else {
        panic!("{operations:?}");
    };
    assert_eq!((&file.old_uri, &file.new_uri), (&base_uri, &root_uri));
    // Refused: a class that's there, and the name of a file that's there.
    assert!(rename(&mut client, 1, 6, "Foo").is_err());
    std::fs::write(mine.join("Taken.uc"), "").unwrap();
    assert!(rename(&mut client, 1, 6, "Taken").is_err());
    client.shutdown();
}

#[test]
fn signature_help_in_calls() {
    use lsp_types::request::SignatureHelpRequest;
    use lsp_types::{
        ParameterLabel, SignatureHelp, SignatureHelpParams, TextDocumentPositionParams,
    };

    let game = tempfile::tempdir().unwrap();
    let root = game.path();
    std::fs::create_dir_all(root.join("System")).unwrap();
    std::fs::write(root.join("System").join("Default.ini"), "[Core.System]\r\n").unwrap();
    let classes = root.join("Engine").join("Classes");
    std::fs::create_dir_all(&classes).unwrap();
    std::fs::write(
        classes.join("Pawn.uc"),
        "class Pawn extends Object;\nfunction Hurt(int Amount,\n    optional float Scale);\n",
    )
    .unwrap();
    let foo = uri(&root.join("Mine").join("Classes").join("Foo.uc"));
    let mut client = Client::start(None);
    let help = |client: &mut Client, line, column| {
        let params = SignatureHelpParams {
            context: None,
            text_document_position_params: TextDocumentPositionParams::new(
                TextDocumentIdentifier::new(foo.clone()),
                Position::new(line, column),
            ),
            work_done_progress_params: Default::default(),
        };
        let found = client
            .request(SignatureHelpRequest::METHOD, params)
            .unwrap();
        serde_json::from_value::<Option<SignatureHelp>>(found).unwrap()
    };
    // The parameter the signature highlights, and which it is.
    let active = |help: &SignatureHelp| {
        let signature = &help.signatures[0];
        let ParameterLabel::LabelOffsets([start, end]) =
            signature.parameters.as_ref().unwrap()[help.active_parameter.unwrap() as usize].label
        else {
            panic!("{help:?}");
        };
        signature.label[start as usize..end as usize].to_string()
    };
    assert_eq!(help(&mut client, 0, 0), None);

    // While a call is being typed, so the text doesn't parse: an inherited
    // function, found in the project's source.
    client.open(
        &foo,
        "class Foo extends Pawn;\nfunction Own(int A, int B) {}\nfunction F()\n{\n    Own(1, 2);\n}\n",
    );
    client.diagnostics();
    client.change(
        &foo,
        2,
        range((5, 0), (5, 0)),
        "    Hurt(1, \n    Own(\n    Nope(\n    if (\n",
    );
    let found = help(&mut client, 5, 12).unwrap();
    assert_eq!(
        found.signatures[0].label,
        "function Hurt(int Amount, optional float Scale);"
    );
    assert_eq!(active(&found), "optional float Scale");
    let found = help(&mut client, 5, 9).unwrap();
    assert_eq!(active(&found), "int Amount");
    // Declared in the file, without its body.
    let found = help(&mut client, 6, 8).unwrap();
    assert_eq!(found.signatures[0].label, "function Own(int A, int B)");
    assert_eq!(active(&found), "int A");
    let found = help(&mut client, 4, 11).unwrap();
    assert_eq!(active(&found), "int B");
    // Not a call of anything known, or not a call.
    assert_eq!(help(&mut client, 7, 9), None);
    assert_eq!(help(&mut client, 8, 8), None);
    assert_eq!(help(&mut client, 3, 1), None);
    client.shutdown();
}

#[test]
fn names_from_other_classes_are_coloured_once_looked_up() {
    use crate::semantic::Kind;
    use lsp_types::request::SemanticTokensFullRequest;
    use lsp_types::{
        SemanticTokens, SemanticTokensParams, SemanticTokensWorkspaceClientCapabilities,
        WorkspaceClientCapabilities,
    };

    let game = tempfile::tempdir().unwrap();
    let root = game.path();
    std::fs::create_dir_all(root.join("System")).unwrap();
    std::fs::write(root.join("System").join("Default.ini"), "[Core.System]\r\n").unwrap();
    let classes = root.join("Engine").join("Classes");
    std::fs::create_dir_all(&classes).unwrap();
    std::fs::write(
        classes.join("Pawn.uc"),
        "class Pawn extends Object;\nenum EMood { MOOD_Calm };\nvar EMood Mood;\n",
    )
    .unwrap();
    let foo = uri(&root.join("Mine").join("Classes").join("Foo.uc"));
    let capabilities = ClientCapabilities {
        workspace: Some(WorkspaceClientCapabilities {
            semantic_tokens: Some(SemanticTokensWorkspaceClientCapabilities {
                refresh_support: Some(true),
            }),
            ..WorkspaceClientCapabilities::default()
        }),
        ..ClientCapabilities::default()
    };
    let mut client = Client::start_with(None, capabilities);
    client.open(
        &foo,
        "class Foo extends Pawn;\nfunction F() { Mood = MOOD_Calm; }\n",
    );
    // Once for the tree, and once more for what the lookups found.
    client.next("workspace/semanticTokens/refresh");
    client.next("workspace/semanticTokens/refresh");
    let params = SemanticTokensParams {
        text_document: TextDocumentIdentifier::new(foo.clone()),
        work_done_progress_params: Default::default(),
        partial_result_params: Default::default(),
    };
    let tokens: SemanticTokens = serde_json::from_value(
        client
            .request(SemanticTokensFullRequest::METHOD, params)
            .unwrap(),
    )
    .unwrap();
    let types: Vec<u32> = tokens.data.iter().map(|t| t.token_type).collect();
    assert!(types.contains(&(Kind::EnumMember as u32)), "{types:?}");
    client.shutdown();
}

#[test]
fn type_mismatches_are_published() {
    let game = tempfile::tempdir().unwrap();
    let root = game.path();
    std::fs::create_dir_all(root.join("System")).unwrap();
    std::fs::write(
        root.join("System").join("Default.ini"),
        "[Core.System]\r\nPaths=../System/*.u\r\n",
    )
    .unwrap();
    let core = root.join("Core").join("Classes");
    std::fs::create_dir_all(&core).unwrap();
    std::fs::write(
        core.join("Object.uc"),
        "class Object;\nfunction TakeName(name N);\n",
    )
    .unwrap();
    let mine = root.join("Mine").join("Classes");
    std::fs::create_dir_all(&mine).unwrap();
    let text = "class Foo extends Object;\n\
        function name F() { local name N; local string S; N = S; TakeName(S); return S; }\n";
    std::fs::write(mine.join("Foo.uc"), text).unwrap();
    let foo = uri(&mine.join("Foo.uc"));
    let mut client = Client::start(None);
    client.open(&foo, text);
    // First the file's own problems, then those of the project lints.
    client.diagnostics();
    let published = client.diagnostics();
    let mut codes: Vec<_> = (published.diagnostics.iter())
        .filter_map(|d| code(d))
        .filter(|c| c.starts_with("C02"))
        .collect();
    codes.sort();
    assert_eq!(codes, ["C025", "C025", "C025"]);
    client.shutdown();
}

#[test]
fn the_project_lints_run_after_each_parse() {
    let game = tempfile::tempdir().unwrap();
    let root = game.path();
    std::fs::create_dir_all(root.join("System")).unwrap();
    std::fs::write(
        root.join("System").join("Default.ini"),
        "[Core.System]\r\nPaths=../System/*.u\r\n",
    )
    .unwrap();
    let core = root.join("Core").join("Classes");
    std::fs::create_dir_all(&core).unwrap();
    let object = core.join("Object.uc");
    std::fs::write(&object, "class Object;\nvar int Flags;\n").unwrap();
    let mine = root.join("Mine").join("Classes");
    std::fs::create_dir_all(&mine).unwrap();
    let text = "class Foo extends Object;\nfunction F() { A = Flags; Gone(); }\n";
    std::fs::write(mine.join("Foo.uc"), text).unwrap();
    let foo = uri(&mine.join("Foo.uc"));
    let mut client = Client::start(None);
    // The names nothing declares, and where, in the next diagnostics.
    let undeclared = |client: &mut Client| {
        let published = client.diagnostics();
        (published.diagnostics.iter())
            .filter(|d| code(d) == Some("C022"))
            .map(|d| {
                (
                    d.range.start.line,
                    d.message.split('`').nth(1).unwrap().to_string(),
                )
            })
            .collect::<Vec<_>>()
    };
    let both = |line| vec![(line, "A".to_string()), (line, "Gone".to_string())];

    client.open(&foo, text);
    // First the file's own problems, then those of the project lints.
    assert_eq!(undeclared(&mut client), []);
    assert_eq!(undeclared(&mut client), both(1));
    // After an edit, the last ones stay, moved, until the lints run again.
    client.change(&foo, 2, range((0, 0), (0, 0)), "\n");
    assert_eq!(undeclared(&mut client), both(2));
    assert_eq!(undeclared(&mut client), both(2));

    // A class that changes on disk is read again; a file that doesn't
    // parse is left out, and one that goes away is dropped.
    std::fs::write(&object, "class Object;\nvar int Flags, A;\n").unwrap();
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
    let file = std::fs::File::options().write(true).open(&object).unwrap();
    file.set_modified(later).unwrap();
    std::fs::write(core.join("Broken.uc"), "class {").unwrap();
    client.change(&foo, 3, range((0, 0), (0, 0)), "\n");
    let _ = undeclared(&mut client);
    assert_eq!(undeclared(&mut client), [(3, "Gone".to_string())]);
    // Another parent: the project is built again, and what `Foo` may
    // inherit from `Missing` isn't known.
    client.change(&foo, 4, range((2, 18), (2, 24)), "Missing");
    let _ = undeclared(&mut client);
    assert_eq!(undeclared(&mut client), []);
    std::fs::remove_file(core.join("Broken.uc")).unwrap();

    // A document that isn't on disk is a class of the project too.
    let fresh = uri(&mine.join("Fresh.uc"));
    client.open(
        &fresh,
        "class Fresh extends Object;\nfunction G() { Nope = 1; }\n",
    );
    let _ = undeclared(&mut client);
    assert_eq!(undeclared(&mut client), [(1, "Nope".to_string())]);
    let other = uri(&mine.join("Other.uc"));
    // Inlay hints come from the project too: `Object`'s function.
    std::fs::write(
        &object,
        "class Object;\nvar int Flags, A;\nfunction Pair(int X, int Y);\n",
    )
    .unwrap();
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(10);
    let file = std::fs::File::options().write(true).open(&object).unwrap();
    file.set_modified(later).unwrap();
    let paired = uri(&mine.join("Paired.uc"));
    client.open(
        &paired,
        "class Paired extends Object;\nfunction G() { Pair(1, 2); }\n",
    );
    let _ = undeclared(&mut client);
    let _ = undeclared(&mut client);
    assert_eq!(
        inlay_hints(&mut client, &paired, (0, 3)),
        [(1, 20, "X:".to_string()), (1, 23, "Y:".to_string())]
    );
    // A class another file of the package declares too, which is kept in
    // its place, has neither.
    let twin = uri(&mine.join("Twin.uc"));
    client.open(
        &twin,
        "class Foo extends Object;\nfunction G() { Pair(1, Nope); }\n",
    );
    assert_eq!(undeclared(&mut client), []);
    assert_eq!(undeclared(&mut client), []);
    assert_eq!(inlay_hints(&mut client, &twin, (0, 3)), []);
    // Open documents are classes of the project, saved or not: `Other`
    // inherits from `Fresh`, which isn't on disk.
    client.open(
        &other,
        "class Other extends Fresh;\nfunction H() { Nope = 2; }\n",
    );
    let _ = undeclared(&mut client);
    assert_eq!(undeclared(&mut client), [(1, "Nope".to_string())]);
    let close = |client: &mut Client, uri: &Uri| {
        client.notify(
            DidCloseTextDocument::METHOD,
            DidCloseTextDocumentParams {
                text_document: TextDocumentIdentifier::new(uri.clone()),
            },
        );
        let published = client.diagnostics();
        assert_eq!(published.uri, *uri);
    };
    // Until it's closed: then it's gone, and what `Other` may inherit
    // isn't known.
    close(&mut client, &fresh);
    client.change(&other, 2, range((0, 0), (0, 0)), "\n");
    let _ = undeclared(&mut client);
    assert_eq!(undeclared(&mut client), []);

    // A class on disk whose document has changes that aren't saved: other
    // documents see the changes, even after the project is built again.
    client.change(&other, 3, range((1, 20), (1, 25)), "Object");
    let _ = undeclared(&mut client);
    assert_eq!(undeclared(&mut client), [(2, "Nope".to_string())]);
    let unsaved = "class Object;\nvar int Flags, A, Nope;\nfunction Pair(int X, int Y);\n";
    let object_uri = uri(&object);
    client.open(&object_uri, unsaved);
    let _ = undeclared(&mut client);
    let _ = undeclared(&mut client);
    let lint_other = |client: &mut Client, version: i32| {
        client.change(&other, version, range((0, 0), (0, 0)), "\n");
        let _ = undeclared(client);
        undeclared(client)
    };
    assert_eq!(lint_other(&mut client, 4), []);
    std::fs::write(core.join("New.uc"), "class New;\n").unwrap();
    assert_eq!(lint_other(&mut client, 5), []);
    // Closed without saving, the file's own table is back.
    close(&mut client, &object_uri);
    assert_eq!(lint_other(&mut client, 6), [(5, "Nope".to_string())]);
    client.shutdown();
}

/// The inlay hints of lines `lines` of `uri`, as (line, column, label).
fn inlay_hints(client: &mut Client, uri: &Uri, lines: (u32, u32)) -> Vec<(u32, u32, String)> {
    use lsp_types::request::InlayHintRequest;
    let params = lsp_types::InlayHintParams {
        text_document: TextDocumentIdentifier::new(uri.clone()),
        range: range((lines.0, 0), (lines.1, 0)),
        work_done_progress_params: Default::default(),
    };
    let found = client.request(InlayHintRequest::METHOD, params).unwrap();
    let hints: Vec<lsp_types::InlayHint> = serde_json::from_value(found).unwrap();
    (hints.into_iter())
        .map(|hint| {
            let lsp_types::InlayHintLabel::String(label) = hint.label else {
                panic!("a label is a string");
            };
            (hint.position.line, hint.position.character, label)
        })
        .collect()
}

#[test]
fn arguments_names_as_inlay_hints() {
    let foo = uri(Path::new("/nowhere/Classes/Foo.uc"));
    let mut client = Client::start(None);
    // Before it's open, none.
    assert_eq!(inlay_hints(&mut client, &foo, (0, 9)), []);
    let text = "class Foo extends Object;\n\
        function Hit(int Damage, bool bFatal) {}\n\
        function F(int Damage)\n\
        {\n\
        \x20   Hit(3, true);\n\
        \x20   Hit(Damage, Damage > 3);\n\
        \x20   Hit(1);\n\
        \x20   Missing(1, Hit(4,));\n\
        }\n";
    client.open(&foo, text);
    client.diagnostics();
    // Not before a name that's the argument's, or in a call of one
    // argument, or of a function that isn't found.
    let all = inlay_hints(&mut client, &foo, (0, 9));
    assert_eq!(
        all,
        [
            (4, 8, "Damage:".to_string()),
            (4, 11, "bFatal:".to_string()),
            (5, 16, "bFatal:".to_string()),
            // One left out has none.
            (7, 19, "Damage:".to_string())
        ]
    );
    // Only those in the range.
    assert_eq!(inlay_hints(&mut client, &foo, (5, 6)), all[2..3]);
    // Through the edits since the last tree: moved, and not where the
    // argument was edited.
    client.change(&foo, 2, range((0, 0), (0, 0)), "\n");
    client.change(&foo, 3, range((5, 8), (5, 9)), "4");
    client.change(&foo, 4, range((9, 0), (9, 0)), "}");
    assert_eq!(
        inlay_hints(&mut client, &foo, (0, 10)),
        all[1..]
            .iter()
            .map(|(l, c, s)| (l + 1, *c, s.clone()))
            .collect::<Vec<_>>()
    );
    client.shutdown();
}

#[test]
fn completes_members_and_names_in_code() {
    use lsp_types::request::{Completion, ResolveCompletionItem};
    use lsp_types::{
        CompletionItem, CompletionList, CompletionParams, CompletionTextEdit,
        TextDocumentPositionParams,
    };

    let game = tempfile::tempdir().unwrap();
    let root = game.path();
    std::fs::create_dir_all(root.join("System")).unwrap();
    std::fs::write(root.join("System").join("Default.ini"), "[Core.System]\r\n").unwrap();
    let classes = root.join("Engine").join("Classes");
    std::fs::create_dir_all(&classes).unwrap();
    std::fs::write(
        classes.join("Pawn.uc"),
        "class Pawn extends Object;\n\
         // How well.\n\
         var int Health;\n\
         const MaxHealth = 100;\n\
         const Speed = 1.5;\n\
         enum EMood { M_Happy, M_Sad };\n\
         var private int Secret;\n\
         struct Hurt { var int Depth; };\n\
         var Hurt LastHurt;\n\
         var array<Pawn> Friends;\n\
         var int Scores[4];\n\
         function Pawn Friend(int I) { return Friends[I]; }\n\
         static function Make();\n\
         function Kill(int Damage, optional bool bGib);\n\
         function Stop();\n\
         delegate OnHit(int Amount);\n\
         native(130) static final operator(24) bool && (bool A, skip bool B);\n",
    )
    .unwrap();
    let foo = uri(&root.join("Mine").join("Classes").join("Foo.uc"));
    let mut client = Client::start(None);
    let complete = |client: &mut Client, line: u32, character: u32| -> Vec<CompletionItem> {
        let params = CompletionParams {
            text_document_position: TextDocumentPositionParams::new(
                TextDocumentIdentifier::new(foo.clone()),
                Position::new(line, character),
            ),
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
            context: None,
        };
        let found = client.request(Completion::METHOD, params).unwrap();
        serde_json::from_value::<Option<CompletionList>>(found)
            .unwrap()
            .map(|list| list.items)
            .unwrap_or_default()
    };
    let labels = |items: &[CompletionItem]| -> Vec<String> {
        let mut items = items.to_vec();
        items.sort_by_key(|i| (i.sort_text.clone(), i.label.to_lowercase()));
        items.into_iter().map(|i| i.label).collect()
    };
    // Before it's open, or parsed, nothing.
    assert!(complete(&mut client, 0, 0).is_empty());

    client.open(
        &foo,
        "class Foo extends Pawn;\n\
         var int Own; var int Spare[MaxHealth];\n\
         function F(Pawn Other, out int Count)\n\
         {\n\
         \x20   local Foo Mine; local int Counts[3];\n\
         \x20   \n\
         }\n",
    );
    client.diagnostics();
    // Types `text` on line 5, and completes at its end.
    let mut version = 1;
    let mut typed = |client: &mut Client, text: &str| {
        version += 1;
        client.change(&foo, version, range((5, 4), (5, 200)), text);
        complete(client, 5, 4 + text.len() as u32)
    };

    // An argument's members: not private ones, nor operators.
    let items = typed(&mut client, "Other.");
    assert_eq!(
        labels(&items),
        [
            "Friend", "Friends", "Health", "Kill", "LastHurt", "Make", "OnHit", "Scores", "Stop"
        ]
    );
    let health = items.iter().find(|i| i.label == "Health").unwrap();
    let owner = health
        .label_details
        .as_ref()
        .unwrap()
        .description
        .as_deref();
    assert_eq!(owner, Some("Pawn"));
    // Each one's type after it, or what it returns, a space apart, and the
    // kind of thing it is.
    let shown = |items: &[CompletionItem], label: &str| {
        let item = items.iter().find(|i| i.label == label).unwrap();
        let detail = item.label_details.as_ref().and_then(|d| d.detail.clone());
        (detail, item.kind.unwrap())
    };
    use lsp_types::CompletionItemKind as K;
    for (label, detail, kind) in [
        ("Health", Some(" int"), K::FIELD),
        ("Scores", Some(" int[4]"), K::FIELD),
        ("LastHurt", Some(" Hurt"), K::FIELD),
        ("Friends", Some(" array<Pawn>"), K::FIELD),
        ("Friend", Some(" Pawn"), K::METHOD),
        ("Stop", None, K::METHOD),
        ("OnHit", None, K::EVENT),
    ] {
        assert_eq!(
            shown(&items, label),
            (detail.map(String::from), kind),
            "{label}"
        );
    }
    // Its details when it's chosen.
    let resolve = |client: &mut Client, item: &CompletionItem| -> CompletionItem {
        let found = client.request(ResolveCompletionItem::METHOD, item).unwrap();
        serde_json::from_value(found).unwrap()
    };
    let resolved = resolve(&mut client, health);
    assert_eq!(resolved.detail.as_deref(), Some("var int Health;"));
    let Some(lsp_types::Documentation::MarkupContent(comment)) = &resolved.documentation else {
        panic!("{resolved:?}");
    };
    assert_eq!(comment.value, "How well.");
    let stale = health.clone();
    let edit = |item: &CompletionItem| match &item.text_edit {
        Some(CompletionTextEdit::Edit(edit)) => (edit.range, edit.new_text.clone()),
        _ => panic!("{item:?}"),
    };
    let named = |items: &[CompletionItem], label: &str| -> CompletionItem {
        items.iter().find(|i| i.label == label).unwrap().clone()
    };
    // Functions with their parentheses, and the cursor in them if they
    // have arguments.
    assert_eq!(edit(&named(&items, "Kill")).1, "Kill($0)");
    assert_eq!(edit(&named(&items, "Stop")).1, "Stop()");
    // What's typed is replaced, all of it; and parentheses already there
    // aren't added again.
    typed(&mut client, "Other.Ki(1);");
    let items = complete(&mut client, 5, 12);
    let (range_, text) = edit(&named(&items, "Kill"));
    assert_eq!((range_, text.as_str()), (range((5, 10), (5, 12)), "Kill"));

    // An older list's items have none; nor have other items.
    assert_eq!(resolve(&mut client, &stale).detail, None);
    let other = CompletionItem {
        label: "Walls".into(),
        ..CompletionItem::default()
    };
    assert_eq!(resolve(&mut client, &other), other);
    // Only those with what's typed in them, in order.
    assert_eq!(labels(&typed(&mut client, "Other.fds")), ["Friends"]);

    // A local's; the class's own first, then its parent's.
    let mine = labels(&typed(&mut client, "Mine."));
    assert_eq!(mine[..4], ["F", "Own", "Spare", "Friend"]);
    // Through members, calls, elements and casts; a struct's fields; an
    // array's own.
    for (text, expected) in [
        ("Other.LastHurt.", &["Depth"][..]),
        ("Other.Friend(1).LastHurt.", &["Depth"]),
        ("Other.Friends[0].LastHurt.", &["Depth"]),
        ("Foo(Other).Own", &["Own"]),
        ("Other.Friends.", &["Insert", "Length", "Remove"]),
        ("Other.Scores.", &[]),
        ("Other.Scores[0].", &[]),
        ("Self.Ow", &["Own"]),
        (
            "default.",
            &["Own", "Spare", "Friends", "Health", "LastHurt", "Scores"],
        ),
        ("Other.default.Health.", &[]),
        ("static.", &["Make"]),
        ("class'Pawn'.static.", &["Make"]),
        ("class'Pawn'.default.LastHurt.", &["Depth"]),
        ("Other.Health.default.", &[]),
        ("class'Pawn'.", &["default", "static"]),
        ("class'Nowhere'.", &["default", "static"]),
        ("Super.", &["Friend", "Kill", "Make", "OnHit", "Stop"]),
        ("Super(Pawn).", &["Friend", "Kill", "Make", "OnHit", "Stop"]),
        ("Super(Nowhere).", &[]),
        ("Global.", &["F", "Friend", "Kill", "Make", "OnHit", "Stop"]),
        ("Nowhere.", &[]),
        ("Texture'A.B'.", &[]),
        ("local Pawn.Hurt Fresh; Fresh.", &["Depth"]),
    ] {
        let items = typed(&mut client, text);
        let mut found = labels(&items);
        if text.ends_with("Own") || text.ends_with("Ow") {
            found.retain(|l| l == "Own");
        }
        assert_eq!(found, expected, "{text}");
    }

    let items = typed(&mut client, "Other.Friends.");
    assert_eq!(shown(&items, "Length"), (Some(" int".into()), K::FIELD));
    assert_eq!(shown(&items, "Remove"), (None, K::METHOD));
    let items = typed(&mut client, "Other.LastHurt.");
    assert_eq!(shown(&items, "Depth"), (Some(" int".into()), K::FIELD));

    // Any name: the function's locals and arguments, the class's members
    // and types, the project's classes and the language's words.
    // Typed locals aren't in the last tree, since the statement after them
    // isn't finished.
    let items = typed(
        &mut client,
        "local array<int> Typed; local class<Pawn> K; A = ",
    );
    let found = labels(&items);
    let expected = [
        "Typed",
        "Mine",
        "Other",
        "Own",
        "F",
        "Health",
        "LastHurt",
        "Friends",
        "Scores",
        "Friend",
        "Make",
        "Kill",
        "Stop",
        "Hurt",
        "Pawn",
        "Self",
        "Super",
        "MaxHealth",
        "EMood",
        "M_Sad",
        "K",
    ];
    for label in expected {
        assert!(found.iter().any(|l| l == label), "{label} in {found:?}");
    }
    assert!(
        !found.iter().any(|l| l == "Secret" || l == "&&"),
        "{found:?}"
    );
    let typed_local = resolve(&mut client, &named(&items, "Typed"));
    assert_eq!(typed_local.detail.as_deref(), Some("local array<int>"));
    let k = resolve(&mut client, &named(&items, "K"));
    assert_eq!(k.detail.as_deref(), Some("local class<Pawn>"));
    assert_eq!(edit(&typed_local).0, range((5, 53), (5, 53)));
    // The tree's say more than the text's: `out`, a static array's size.
    for (label, detail, kind) in [
        ("Typed", Some(" array<int>"), K::VARIABLE),
        ("Count", Some(" int"), K::REFERENCE),
        ("Counts", Some(" int[3]"), K::VARIABLE),
        ("Other", Some(" Pawn"), K::VARIABLE),
        ("Spare", Some(" int[MaxHealth]"), K::FIELD),
        ("MaxHealth", Some(" int"), K::CONSTANT),
        ("Speed", Some(" float"), K::CONSTANT),
        ("M_Sad", Some(" EMood"), K::ENUM_MEMBER),
        ("EMood", None, K::ENUM),
        ("Pawn", None, K::CLASS),
    ] {
        assert_eq!(
            shown(&items, label),
            (detail.map(String::from), kind),
            "{label}"
        );
    }
    let counts = resolve(&mut client, &named(&items, "Counts"));
    assert_eq!(
        counts.detail.as_deref(),
        Some("local Foo Mine; local int Counts[3];")
    );
    // Outside a function: the class's.
    let items = complete(&mut client, 1, 12);
    assert!(labels(&items).contains(&"Own".to_string()));
    assert!(!labels(&items).contains(&"Other".to_string()));
    // Not in a comment.
    assert!(typed(&mut client, "// Other.").is_empty());

    // A class whose parent isn't in the project: no `Super`.
    let lone = uri(&root.join("Mine").join("Classes").join("Lone.uc"));
    client.open(&lone, "class Lone extends Missing;\nfunction G()\n{\n}\n");
    while client.diagnostics().uri != lone {}
    client.change(&lone, 2, range((2, 1), (2, 1)), "\n    Super.");
    let params = CompletionParams {
        text_document_position: TextDocumentPositionParams::new(
            TextDocumentIdentifier::new(lone.clone()),
            Position::new(3, 10),
        ),
        work_done_progress_params: Default::default(),
        partial_result_params: Default::default(),
        context: None,
    };
    let found = client.request(Completion::METHOD, params).unwrap();
    let list = serde_json::from_value::<Option<CompletionList>>(found).unwrap();
    assert_eq!(list.map(|l| l.items.len()), Some(0));
    client.shutdown();

    // An editor that takes the range from the list: the items don't each
    // carry it.
    let capabilities: lsp_types::ClientCapabilities = serde_json::from_value(serde_json::json!({
        "textDocument": { "completion": { "completionList": { "itemDefaults": ["editRange"] } } }
    }))
    .unwrap();
    let mut client = Client::start_with(None, capabilities);
    client.open(&lone, "class Lone extends Pawn;\nfunction G()\n{\n}\n");
    while client.diagnostics().uri != lone {}
    client.change(&lone, 2, range((2, 1), (2, 1)), "\n    Self.l");
    let params = CompletionParams {
        text_document_position: TextDocumentPositionParams::new(
            TextDocumentIdentifier::new(lone.clone()),
            Position::new(3, 10),
        ),
        work_done_progress_params: Default::default(),
        partial_result_params: Default::default(),
        context: None,
    };
    let list = client.request(Completion::METHOD, params).unwrap();
    assert_eq!(
        list["itemDefaults"]["editRange"],
        serde_json::to_value(range((3, 9), (3, 10))).unwrap()
    );
    let items = list["items"].as_array().unwrap();
    let kill = items.iter().find(|i| i["label"] == "Kill").unwrap();
    assert_eq!(kill["textEditText"], "Kill($0)");
    assert_eq!(kill.get("textEdit"), None);
    let health = items.iter().find(|i| i["label"] == "Health").unwrap();
    assert_eq!(
        (health.get("textEdit"), health.get("textEditText")),
        (None, None)
    );
    let constant = items.iter().find(|i| i["label"] == "MaxHealth");
    assert_eq!(constant, None);
    client.shutdown();
}

#[test]
fn an_ambiguous_reference_offers_each_object() {
    // `MyTex.utx` has `Brick` in `Walls` and in `Old`.
    let game = crate::library::tests::game();
    let mine = game.path().join("Mine").join("Classes");
    std::fs::create_dir_all(&mine).unwrap();
    let text = "class Foo extends Object;\nvar Texture T;\ndefaultproperties\n{\n    T=Texture'MyTex.Brick'\n}\n";
    std::fs::write(mine.join("Foo.uc"), text).unwrap();
    let foo = uri(&mine.join("Foo.uc"));
    let mut client = Client::start(None);
    client.open(&foo, text);
    // The file's own problems, then the project lints'.
    client.diagnostics();
    let published = client.diagnostics();
    let s025: Vec<_> = (published.diagnostics.iter())
        .filter(|d| code(d) == Some("S025"))
        .collect();
    assert_eq!(s025.len(), 1, "{:?}", published.diagnostics);
    assert_eq!(s025[0].range, range((4, 14), (4, 25)));

    let actions = client.code_actions(&foo, range((4, 16), (4, 16)), None);
    let fixes: Vec<_> = (actions.iter())
        .filter_map(|action| match action {
            CodeActionOrCommand::CodeAction(action) => Some(action),
            CodeActionOrCommand::Command(_) => None,
        })
        .filter(|action| action.kind == Some(CodeActionKind::QUICKFIX))
        .map(|action| {
            let edits = &action.edit.as_ref().unwrap().changes.as_ref().unwrap()[&foo];
            (
                action.title.as_str(),
                edits[0].new_text.as_str(),
                action.is_preferred,
            )
        })
        .collect();
    assert_eq!(
        fixes,
        [
            (
                "Use `Texture'MyTex.Walls.Brick'`",
                "MyTex.Walls.Brick",
                Some(false)
            ),
            (
                "Use `Texture'MyTex.Old.Brick'`",
                "MyTex.Old.Brick",
                Some(false)
            ),
        ]
    );
    // Neither is a safe fix, so fixing everything leaves it.
    assert!(
        client
            .code_actions(&foo, range((4, 16), (4, 16)), Some(super::server::FIX_ALL))
            .is_empty()
    );
    client.shutdown();
}

#[test]
fn a_reference_that_no_object_matches_is_an_error() {
    // `MyTex.utx` has `Brick`, but no `Bricc`, and there's no `Gone`.
    let game = crate::library::tests::game();
    let mine = game.path().join("Mine").join("Classes");
    std::fs::create_dir_all(&mine).unwrap();
    let text = "class Foo extends Object;\nvar Texture T, U;\ndefaultproperties\n{\n    T=Texture'MyTex.Bricc'\n    U=Texture'Gone.Brick'\n}\n";
    std::fs::write(mine.join("Foo.uc"), text).unwrap();
    let foo = uri(&mine.join("Foo.uc"));
    let mut client = Client::start(None);
    client.open(&foo, text);
    // The file's own problems, then the project lints'.
    client.diagnostics();
    let published = client.diagnostics();
    let c026: Vec<_> = (published.diagnostics.iter())
        .filter(|d| code(d) == Some("C026"))
        .map(|d| (d.range, d.severity))
        .collect();
    assert_eq!(
        c026,
        [
            (
                range((4, 14), (4, 25)),
                Some(lsp_types::DiagnosticSeverity::ERROR)
            ),
            (
                range((5, 14), (5, 24)),
                Some(lsp_types::DiagnosticSeverity::ERROR)
            ),
        ],
        "{:?}",
        published.diagnostics
    );
    client.shutdown();
}

/// The Markdown of a hover at `at` in `uri`, if there's one.
fn hover_at(client: &mut Client, uri: &Uri, at: (u32, u32)) -> Option<String> {
    use lsp_types::request::HoverRequest;
    let params = lsp_types::HoverParams {
        text_document_position_params: lsp_types::TextDocumentPositionParams::new(
            TextDocumentIdentifier::new(uri.clone()),
            Position::new(at.0, at.1),
        ),
        work_done_progress_params: Default::default(),
    };
    let hover = client.request(HoverRequest::METHOD, params).unwrap();
    let hover: Option<lsp_types::Hover> = serde_json::from_value(hover).unwrap();
    hover.map(|hover| match hover.contents {
        lsp_types::HoverContents::Markup(markup) => markup.value,
        other => panic!("{other:?}"),
    })
}

#[test]
fn hovering_over_an_objects_path_shows_it_and_a_textures_picture() {
    // `MyTex.utx` has `Brick` in two groups, `Boom`, a sound, and `Sky`, a
    // texture with no data; `Pics.utx` has `Wide`, 512×256, RGBA8.
    let game = crate::library::tests::game();
    let system = game.path().join("System");
    let packages =
        usagi_pkg::Packages::new(vec![usagi_pkg::SearchPath::from_pattern(&system, "*.u")]);
    let mut editor = usagi_pkg::PackageEditor::create("Pics", 0x9E2A83C1, 128, 0).unwrap();
    let engine = (editor.import("Core", "Package", usagi_pkg::ObjectRef::Null, "Engine")).unwrap();
    let class = editor.import("Core", "Class", engine, "Texture").unwrap();
    // `Format=5`, `TEXF_RGBA8`, then `None`.
    let mut tags = crate::common::index(editor.name("Format") as i32);
    tags.extend([0x50 | 1, 1, 5]);
    tags.extend(crate::common::index(editor.name("None") as i32));
    let pixels: Vec<u8> = (0..512 * 256).flat_map(|_| [0, 128, 255, 255]).collect();
    let (width, height) = (512, 256);
    editor.add(
        class,
        usagi_pkg::ObjectRef::Null,
        "Wide",
        usagi_pkg::ObjectFlags(0x0007_0004),
        move |offset| {
            let mut texture = usagi_pkg::Texture {
                mips: vec![usagi_pkg::Mipmap {
                    data: usagi_pkg::archive::LazyArray {
                        seek_pos: None,
                        items: pixels.clone(),
                    },
                    u_size: width,
                    v_size: height,
                    u_bits: 9,
                    v_bits: 8,
                }],
            };
            let mut saver = usagi_pkg::archive::Saver::new(128, 0).at(offset + tags.len());
            usagi_pkg::archive::Serialize::serialize(&mut texture, &mut saver).unwrap();
            Ok([tags.clone(), saver.into_bytes()].concat())
        },
    );
    editor
        .save(&packages, &game.path().join("Textures").join("Pics.utx"))
        .unwrap();

    let mine = game.path().join("Mine").join("Classes");
    std::fs::create_dir_all(&mine).unwrap();
    let text = "class Foo extends Object;\n\
        defaultproperties\n\
        {\n\
        \x20   A=Texture'Pics.Wide'\n\
        \x20   B=Sound'MyTex.Boom'\n\
        \x20   C=Texture'MyTex.Brick'\n\
        \x20   D=Texture'MyTex.Gone'\n\
        \x20   E=Texture'MyTex.Sky'\n\
        \x20   F=Material'Pics.Wide'\n\
        }\n";
    std::fs::write(mine.join("Foo.uc"), text).unwrap();
    let foo = uri(&mine.join("Foo.uc"));
    let mut client = Client::start(None);
    client.open(&foo, text);
    client.diagnostics();

    let wide = hover_at(&mut client, &foo, (3, 18)).unwrap();
    let (about, picture) = wide
        .split_once("\n\n![Wide](data:image/png;base64,")
        .unwrap();
    assert_eq!(
        about,
        "Texture `Pics.Wide`\n\nTEXF_RGBA8, 512×256, 1 mipmap"
    );
    // A PNG's signature.
    assert!(picture.starts_with("iVBORw0KGgo"), "{picture}");
    assert!(picture.ends_with(')'));
    // A subclass's reference finds it too.
    assert_eq!(
        hover_at(&mut client, &foo, (8, 18))
            .as_deref()
            .map(|h| &h[..20]),
        Some("Texture `Pics.Wide`\n")
    );
    assert_eq!(
        hover_at(&mut client, &foo, (4, 16)).as_deref(),
        Some("Sound `MyTex.Boom`")
    );
    assert_eq!(
        hover_at(&mut client, &foo, (5, 18)).as_deref(),
        Some(
            "Matches 2 objects, and UCC takes whichever it loaded last:\n\n\
             - Texture `MyTex.Walls.Brick`\n\
             - Texture `MyTex.Old.Brick`"
        )
    );
    assert_eq!(hover_at(&mut client, &foo, (6, 18)), None);
    let sky = hover_at(&mut client, &foo, (7, 18)).unwrap();
    assert!(
        sky.starts_with("Texture `MyTex.Sky`\n\n*Can't be shown: "),
        "{sky}"
    );
    client.shutdown();
}

#[test]
fn the_outline_from_the_last_tree() {
    use lsp_types::request::DocumentSymbolRequest;
    use lsp_types::{DocumentSymbol, DocumentSymbolParams, SymbolKind};

    let dir = tempfile::tempdir().unwrap();
    let foo = uri(&dir.path().join("Foo.uc"));
    let mut client = Client::start(None);
    let outline = |client: &mut Client| {
        let params = DocumentSymbolParams {
            text_document: TextDocumentIdentifier::new(foo.clone()),
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        };
        let found = client
            .request(DocumentSymbolRequest::METHOD, params)
            .unwrap();
        serde_json::from_value::<Option<Vec<DocumentSymbol>>>(found).unwrap()
    };
    // Nothing before the document is open.
    assert_eq!(outline(&mut client), None);

    let text = "class Foo extends Actor;\n\
                const Max = 3;\n\
                var int A, B;\n\
                enum EKind { K_One, K_Two };\n\
                struct S { var float X; };\n\
                function int F(int Arg) { local int L; return Arg; }\n\
                state Idle extends Base\n\
                {\n\
                    function G() {}\n\
                Begin:\n\
                    Sleep(1);\n\
                }\n";
    client.open(&foo, text);
    // Asked before the first parse is done, the outline waits for it,
    // rather than answering with nothing the editor would keep.
    let mut lines = Vec::new();
    flat(&outline(&mut client).unwrap(), &mut lines, 0);
    // (name, kind, detail, range, children), flattened depth first.
    fn flat(symbols: &[DocumentSymbol], out: &mut Vec<String>, depth: usize) {
        for s in symbols {
            out.push(format!(
                "{}{} {:?} {:?} {}:{}-{}:{}",
                "  ".repeat(depth),
                s.name,
                s.kind,
                s.detail,
                s.range.start.line,
                s.range.start.character,
                s.range.end.line,
                s.range.end.character,
            ));
            assert!(s.range.start <= s.selection_range.start);
            assert!(s.selection_range.end <= s.range.end);
            flat(s.children.as_deref().unwrap_or_default(), out, depth + 1);
        }
    }
    let expected = [
        format!(
            "Foo {:?} Some(\"extends Actor\") 0:0-12:0",
            SymbolKind::CLASS
        ),
        format!("  Max {:?} None 1:0-1:14", SymbolKind::CONSTANT),
        format!("  A {:?} Some(\"int\") 2:0-2:13", SymbolKind::FIELD),
        format!("  B {:?} Some(\"int\") 2:0-2:13", SymbolKind::FIELD),
        format!("  EKind {:?} None 3:0-3:27", SymbolKind::ENUM),
        format!("    K_One {:?} None 3:13-3:18", SymbolKind::ENUM_MEMBER),
        format!("    K_Two {:?} None 3:20-3:25", SymbolKind::ENUM_MEMBER),
        format!("  S {:?} None 4:0-4:25", SymbolKind::STRUCT),
        format!("    X {:?} Some(\"float\") 4:11-4:23", SymbolKind::FIELD),
        format!("  F {:?} Some(\"int\") 5:0-5:52", SymbolKind::METHOD),
        format!(
            "  Idle {:?} Some(\"extends Base\") 6:0-11:1",
            SymbolKind::NAMESPACE
        ),
        format!("    G {:?} None 8:0-8:15", SymbolKind::METHOD),
        format!("    Begin {:?} None 9:0-9:5", SymbolKind::KEY),
    ];
    assert_eq!(lines, expected);

    // Typing a broken line into `F` keeps the last tree: `F` stretches over
    // it and what follows moves down.
    client.change(&foo, 2, range((5, 25), (5, 25)), "\n    x = ;\n");
    client.diagnostics();
    let mut lines = Vec::new();
    flat(&outline(&mut client).unwrap(), &mut lines, 0);
    assert!(lines.contains(&format!(
        "  F {:?} Some(\"int\") 5:0-7:27",
        SymbolKind::METHOD
    )));
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("  Idle") && l.ends_with("8:0-13:1"))
    );

    // A name edited since is left out, with what it holds.
    client.change(&foo, 3, range((4, 7), (4, 8)), "T");
    client.diagnostics();
    let mut lines = Vec::new();
    flat(&outline(&mut client).unwrap(), &mut lines, 0);
    assert!(
        !lines
            .iter()
            .any(|l| l.trim_start().starts_with("S ") || l.contains(" X "))
    );
    assert_eq!(lines.len(), expected.len() - 2);
}

/// Waits for diagnostics of `uri` whose C022s and C026s are on the lines
/// `expected`, skipping others: how often a document is linted again depends
/// on when the packages are checked.
fn wait_for(client: &mut Client, uri: &Uri, expected: &[(&str, u32)]) {
    loop {
        let published = client.diagnostics();
        let found: Vec<_> = (published.diagnostics.iter())
            .filter_map(|d| Some((code(d)?, d.range.start.line)))
            .filter(|(code, _)| ["C022", "C026"].contains(code))
            .collect();
        if published.uri == *uri && found == expected {
            return;
        }
    }
}

/// Gives a file a time `seconds` from now, as saving it again would.
fn touch(path: &Path, seconds: u64) {
    let time = std::time::SystemTime::now() + Duration::from_secs(seconds);
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(time).unwrap();
}

#[test]
fn open_documents_are_linted_again_when_a_package_changes() {
    use crate::common::builder::Builder;
    let game = crate::library::tests::game();
    let system = game.path().join("System");
    let my_tex = game.path().join("Textures").join("MyTex.utx");
    let mine = game.path().join("Mine").join("Classes");
    std::fs::create_dir_all(&mine).unwrap();
    let text = "class Foo extends Object;\nvar Texture T;\ndefaultproperties\n{\n    T=Texture'MyTex.Moon'\n}\n";
    std::fs::write(mine.join("Foo.uc"), text).unwrap();
    let foo = uri(&mine.join("Foo.uc"));
    let mut client = Client::start(None);
    client.open(&foo, text);
    wait_for(&mut client, &foo, &[("C026", 4)]);

    // Nothing is edited from here on. The object is added, and removed.
    crate::library::tests::textures(game.path(), &["Moon"]);
    touch(&my_tex, 10);
    wait_for(&mut client, &foo, &[]);
    crate::library::tests::textures(game.path(), &[]);
    touch(&my_tex, 20);
    wait_for(&mut client, &foo, &[("C026", 4)]);

    // A package that's new, with a class.
    client.change(&foo, 2, range((4, 0), (4, 99)), "    T=Texture'New.Sun'");
    wait_for(&mut client, &foo, &[("C026", 4)]);
    let mut b = Builder::new();
    let engine = b.package("Engine");
    let texture = b.import("Core", "Class", engine, "Texture");
    b.export(texture, 0, "Sun");
    b.write(&game.path().join("Textures"), "New.utx");
    // Its folder's time may be too coarse to differ; the next package's
    // time isn't.
    touch(&system.join("Core.u"), 30);
    wait_for(&mut client, &foo, &[]);
    client.shutdown();
}

#[test]
fn the_project_lints_go_on_when_reading_a_package_fails() {
    use crate::common::builder::Builder;
    let game = crate::library::tests::game();
    let mine = game.path().join("Mine").join("Classes");
    std::fs::create_dir_all(&mine).unwrap();
    // A path with no texture of the name reads no class's data.
    let text = "class Foo extends Object;\nvar Texture T;\ndefaultproperties\n{\n    T=Texture'MyTex.Moon'\n}\n";
    std::fs::write(mine.join("Foo.uc"), text).unwrap();
    let foo = uri(&mine.join("Foo.uc"));
    let mut client = Client::start(None);
    client.open(&foo, text);
    wait_for(&mut client, &foo, &[("C026", 4)]);

    // `Engine.u` changes but keeps its time, so that only reading its data
    // (`Texture`'s parent, to see that it isn't a `Sound`) finds out.
    let system = game.path().join("System");
    let engine = system.join("Engine.u");
    let time = std::fs::metadata(&engine).unwrap().modified().unwrap();
    let mut b = Builder::new();
    b.class("Other", 0, 0, Vec::new());
    b.write(&system, "Engine.u");
    let file = std::fs::File::options().write(true).open(&engine).unwrap();
    file.set_modified(time).unwrap();
    client.change(&foo, 2, range((4, 0), (4, 99)), "\n    T=Sound'MyTex.Sky'");
    wait_for(&mut client, &foo, &[("C026", 5)]);
    client.change(&foo, 3, range((0, 0), (0, 0)), "\n");
    wait_for(&mut client, &foo, &[("C026", 6)]);
    client.shutdown();
}
