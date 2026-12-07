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
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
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
        client.request("textDocument/hover", serde_json::json!({})),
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
    assert!(types.contains(&10) && types.contains(&11), "{types:?}");
    // A document that isn't open has none.
    let other = uri(&dir.path().join("Bar.uc"));
    assert_eq!(highlight(&mut client, &other), None);
    client.shutdown();
}
