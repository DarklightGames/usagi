//! A language server for UnrealScript, which `usagi lsp` runs over standard
//! input and output (see `docs/LANGUAGE_SERVER.md`).
//!
//! The main loop ([`server`]) keeps the documents and answers the editor; a
//! worker thread ([`worker`]) parses and formats them, since the parser needs
//! a large stack and takes long enough on a big file that the editor
//! shouldn't wait on it.

mod analysis;
mod classes;
mod compiled;
mod completion;
mod document;
mod edits;
mod library;
mod members;
mod navigation;
mod objects;
mod outline;
mod project;
mod semantic;
mod server;
mod signature;
mod times;
mod worker;

use std::path::{Path, PathBuf};

use lsp_server::Connection;
use lsp_types::{
    CodeActionKind, CodeActionOptions, CodeActionProviderCapability, CompletionOptions,
    InitializeParams, OneOf, RenameOptions, SemanticTokensFullOptions, SemanticTokensOptions,
    ServerCapabilities, ServerInfo, SignatureHelpOptions, TextDocumentSyncCapability,
    TextDocumentSyncKind, Uri,
};

/// Runs the server on standard input and output until the editor shuts it
/// down.
pub fn run_stdio() -> Result<(), String> {
    let (connection, io_threads) = Connection::stdio();
    run(connection)?;
    io_threads.join().map_err(|e| e.to_string())
}

/// Runs the server on `connection`: initializes, then answers until the
/// editor shuts it down.
pub fn run(connection: Connection) -> Result<(), String> {
    let (id, params) = connection.initialize_start().map_err(|e| e.to_string())?;
    let params: InitializeParams = serde_json::from_value(params).map_err(|e| e.to_string())?;
    let result = serde_json::json!({
        "capabilities": capabilities(),
        "serverInfo": ServerInfo {
            name: "usagi".to_string(),
            version: Some(env!("CARGO_PKG_VERSION").to_string()),
        },
    });
    connection
        .initialize_finish(id, result)
        .map_err(|e| e.to_string())?;

    let (jobs, job_receiver) = crossbeam_channel::unbounded();
    let (results, result_receiver) = crossbeam_channel::unbounded();
    let worker = worker::spawn(
        job_receiver,
        results,
        connection.sender.clone(),
        roots(&params),
    );
    let (completions, completion_receiver) = crossbeam_channel::unbounded();
    let packages = completion::spawn(
        completion_receiver,
        connection.sender.clone(),
        roots(&params),
    );
    let refresh = (params.capabilities.workspace.as_ref())
        .and_then(|w| w.semantic_tokens.as_ref())
        .and_then(|s| s.refresh_support)
        .unwrap_or(false);
    let item_defaults = (params.capabilities.text_document.as_ref())
        .and_then(|t| t.completion.as_ref())
        .and_then(|c| c.completion_list.as_ref())
        .and_then(|l| l.item_defaults.as_ref())
        .is_some_and(|defaults| defaults.iter().any(|d| d == "editRange"));
    let rename_files = (params.capabilities.workspace.as_ref())
        .and_then(|w| w.workspace_edit.as_ref())
        .is_some_and(|e| {
            e.document_changes == Some(true)
                && (e.resource_operations.as_ref())
                    .is_some_and(|ops| ops.contains(&lsp_types::ResourceOperationKind::Rename))
        });
    let outcome = server::Server::new(
        connection.sender.clone(),
        jobs,
        result_receiver,
        completions,
        refresh,
        item_defaults,
        rename_files,
    )
    .run(&connection);
    // The server has dropped the queues, so the threads finish.
    let _ = worker.join();
    let _ = packages.join();
    outcome
}

fn capabilities() -> ServerCapabilities {
    ServerCapabilities {
        text_document_sync: Some(TextDocumentSyncCapability::Kind(
            TextDocumentSyncKind::INCREMENTAL,
        )),
        document_formatting_provider: Some(OneOf::Left(true)),
        code_action_provider: Some(CodeActionProviderCapability::Options(CodeActionOptions {
            code_action_kinds: Some(vec![
                CodeActionKind::QUICKFIX,
                CodeActionKind::from(server::FIX_ALL),
            ]),
            ..CodeActionOptions::default()
        })),
        hover_provider: Some(true.into()),
        document_symbol_provider: Some(OneOf::Left(true)),
        definition_provider: Some(OneOf::Left(true)),
        references_provider: Some(OneOf::Left(true)),
        inlay_hint_provider: Some(OneOf::Left(true)),
        completion_provider: Some(CompletionOptions {
            trigger_characters: Some(vec!["'".to_string(), ".".to_string()]),
            resolve_provider: Some(true),
            ..CompletionOptions::default()
        }),
        rename_provider: Some(OneOf::Right(RenameOptions {
            prepare_provider: Some(true),
            work_done_progress_options: Default::default(),
        })),
        signature_help_provider: Some(SignatureHelpOptions {
            trigger_characters: Some(vec!["(".to_string(), ",".to_string()]),
            retrigger_characters: Some(vec![",".to_string()]),
            work_done_progress_options: Default::default(),
        }),
        semantic_tokens_provider: Some(
            SemanticTokensOptions {
                legend: semantic::legend(),
                full: Some(SemanticTokensFullOptions::Bool(true)),
                ..SemanticTokensOptions::default()
            }
            .into(),
        ),
        ..ServerCapabilities::default()
    }
}

/// The workspace's folders, for documents that aren't files.
fn roots(params: &InitializeParams) -> Vec<PathBuf> {
    match &params.workspace_folders {
        Some(folders) => folders.iter().filter_map(|f| uri_to_path(&f.uri)).collect(),
        #[allow(deprecated)]
        None => params.root_uri.iter().filter_map(uri_to_path).collect(),
    }
}

/// The path of a `file:` URI, or `None` for any other (an unsaved document).
pub fn uri_to_path(uri: &Uri) -> Option<PathBuf> {
    let rest = uri.as_str().strip_prefix("file://")?;
    // Past the authority, which is empty for a local file.
    let path = percent_decode(&rest[rest.find('/')?..])?;
    // `file:///C:/x` is `C:/x` on Windows.
    let path = match path.as_bytes() {
        [b'/', drive, b':', ..] if cfg!(windows) && drive.is_ascii_alphabetic() => &path[1..],
        _ => &path,
    };
    Some(PathBuf::from(path))
}

/// The `file:` URI of an absolute path.
pub fn path_to_uri(path: &Path) -> Option<Uri> {
    let text = path.to_string_lossy().replace('\\', "/");
    // `C:/x` is `file:///C:/x`.
    let text = if text.starts_with('/') {
        text
    } else {
        format!("/{text}")
    };
    let mut uri = String::from("file://");
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~:".contains(&byte) {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri.parse().ok()
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            decoded.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            decoded.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

#[cfg(test)]
mod tests;

/// The package builder `usagi-pkg`'s tests use.
#[cfg(test)]
#[path = "../../usagi-pkg/tests/common/mod.rs"]
mod common;
