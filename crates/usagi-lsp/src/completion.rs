//! Where completion applies: inside an object's path (`Texture'Pkg.Gr`),
//! found with the lexer alone, so it works in a file the parser rejects
//! (see `docs/LANGUAGE_SERVER.md`).

use std::ops::Range;
use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;

use crossbeam_channel::{Receiver, Sender};
use lsp_server::{Message, RequestId, Response};
use lsp_types::{
    CompletionItem, CompletionItemKind, CompletionItemLabelDetails, CompletionList,
    CompletionTextEdit, Range as LspRange, TextEdit,
};
use usagi_core::lexer::{TokenKind, lex};

use crate::library::{Found, ItemKind, Library};

/// The object reference the cursor is in.
#[derive(Debug, PartialEq, Eq)]
pub struct Context {
    /// The class before the quote, as written (`Texture`, `class`).
    pub class: String,
    /// The segments before the one being typed: the package, then groups.
    pub path: Vec<String>,
    /// The segment being typed, up to the cursor.
    pub partial: String,
    /// The bytes an item replaces: the segment being typed, all of it, up
    /// to the next `.` or the closing quote.
    pub replace: Range<usize>,
}

/// The object reference at `offset` in `text`, if the cursor is in one's
/// path: after its opening quote, and before its closing quote, if it has
/// one.
pub fn context(text: &str, offset: usize) -> Option<Context> {
    let tokens = lex(text);
    let i = tokens.iter().position(|t| {
        let closed = t.span.len() > 1 && text[t.span.clone()].ends_with('\'');
        let end = if closed { t.span.end - 1 } else { t.span.end };
        t.kind == TokenKind::ObjectPath && t.span.start < offset && offset <= end
    })?;
    let token = &tokens[i];
    let class = tokens[..i]
        .iter()
        .rev()
        .find(|t| t.kind != TokenKind::Whitespace)
        .expect("an object's path follows its class");
    let typed = &text[token.span.start + 1..offset];
    let segment_start = typed
        .rfind('.')
        .map_or(token.span.start + 1, |dot| token.span.start + 2 + dot);
    let rest = &text[offset..token.span.end];
    let segment_end = offset + rest.find(['.', '\'']).unwrap_or(rest.len());
    let mut path: Vec<String> = typed.split('.').map(str::to_string).collect();
    let partial = path.pop().expect("split gives one part at least");
    Some(Context {
        class: text[class.span.clone()].to_string(),
        path,
        partial,
        replace: segment_start..segment_end,
    })
}

/// A completion for the packages thread to answer.
pub struct Job {
    pub id: RequestId,
    /// The folder of the document, to find its game from.
    pub dir: Option<PathBuf>,
    pub context: Context,
    /// [`Context::replace`] in the document, and the text there.
    pub range: LspRange,
    pub replaced: String,
}

/// Starts the thread that reads the games' packages and answers
/// completions. It runs until `jobs` is closed.
pub fn spawn(
    jobs: Receiver<Job>,
    client: Sender<Message>,
    roots: Vec<PathBuf>,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("usagi-lsp-packages".to_string())
        .spawn(move || {
            let mut library = Library::default();
            while let Ok(job) = jobs.recv() {
                let dir = job.dir.clone().or_else(|| roots.first().cloned());
                let found = match dir {
                    None => Err(
                        "this document isn't in a folder, so its game can't be found".to_string(),
                    ),
                    Some(dir) => panic::catch_unwind(AssertUnwindSafe(|| {
                        library.complete(&dir, &job.context)
                    }))
                    .unwrap_or_else(|_| {
                        // Start over: what was read may be half-read.
                        library = Library::default();
                        Err("reading the game's packages failed".to_string())
                    }),
                };
                let list = completion_list(&job, found);
                let _ = client.send(Response::new_ok(job.id, list).into());
            }
        })
        .expect("the packages thread starts")
}

fn completion_list(job: &Job, found: Result<Found, String>) -> CompletionList {
    let found = match found {
        Ok(found) => found,
        // Why there's nothing, as an item that changes nothing.
        Err(message) => {
            return CompletionList {
                is_incomplete: true,
                items: vec![CompletionItem {
                    label: message,
                    kind: Some(CompletionItemKind::TEXT),
                    filter_text: Some(job.context.partial.clone()),
                    text_edit: Some(CompletionTextEdit::Edit(TextEdit::new(
                        job.range,
                        job.replaced.clone(),
                    ))),
                    ..CompletionItem::default()
                }],
            };
        }
    };
    let items = (found.items.into_iter())
        .map(|item| {
            let (kind, order) = match item.kind {
                ItemKind::Package => (CompletionItemKind::MODULE, 0),
                ItemKind::Group => (CompletionItemKind::FOLDER, 0),
                ItemKind::Object if item.detail.eq_ignore_ascii_case("class") => {
                    (CompletionItemKind::CLASS, 1)
                }
                ItemKind::Object => (CompletionItemKind::VALUE, 1),
            };
            // A package or group goes on: `.` accepts it and lists what's
            // in it.
            let goes_on = item.kind != ItemKind::Object;
            // Groups first, then objects by name, then by group.
            let sort = format!("{order}{}\u{0}{}", item.name, item.group).to_lowercase();
            CompletionItem {
                kind: Some(kind),
                detail: Some(item.detail),
                label_details: (!item.group.is_empty()).then(|| CompletionItemLabelDetails {
                    detail: None,
                    description: Some(item.group.clone()),
                }),
                sort_text: Some(sort),
                filter_text: Some(item.name.clone()),
                text_edit: Some(CompletionTextEdit::Edit(TextEdit::new(
                    job.range,
                    item.insert,
                ))),
                commit_characters: goes_on.then(|| vec![".".to_string()]),
                label: item.name,
                ..CompletionItem::default()
            }
        })
        .collect();
    CompletionList {
        is_incomplete: found.incomplete,
        items,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The context at the `|` in `text`.
    fn at(text: &str) -> Option<(String, Vec<String>, String, String)> {
        let offset = text.find('|').unwrap();
        let text = text.replace('|', "");
        context(&text, offset).map(|c| {
            let replaced = text[c.replace.clone()].to_string();
            (c.class, c.path, c.partial, replaced)
        })
    }

    fn found(
        class: &str,
        path: &[&str],
        partial: &str,
        replaced: &str,
    ) -> Option<(String, Vec<String>, String, String)> {
        Some((
            class.to_string(),
            path.iter().map(|s| s.to_string()).collect(),
            partial.to_string(),
            replaced.to_string(),
        ))
    }

    #[test]
    fn the_segment_being_typed() {
        assert_eq!(at("X = Texture'|"), found("Texture", &[], "", ""));
        assert_eq!(at("X = Texture'Pk|"), found("Texture", &[], "Pk", "Pk"));
        assert_eq!(at("X = Texture'Pkg.|"), found("Texture", &["Pkg"], "", ""));
        assert_eq!(
            at("X = Texture'Pkg.Group.Br|ick';"),
            found("Texture", &["Pkg", "Group"], "Br", "Brick")
        );
        assert_eq!(
            at("X = Texture'Pkg.|Group.Brick'"),
            found("Texture", &["Pkg"], "", "Group")
        );
        assert_eq!(at("X = class 'Eng|"), found("class", &[], "Eng", "Eng"));
        // Up to the end of the line, if the quote isn't closed.
        assert_eq!(
            at("X = Sound'A.B|\nY = 1;"),
            found("Sound", &["A"], "B", "B")
        );
    }

    #[test]
    fn not_in_an_objects_path() {
        // Before the quote, after the closing one, and in a name.
        assert_eq!(at("X = Texture|'Pkg.Brick';"), None);
        assert_eq!(at("X = Texture'Pkg.Brick'|;"), None);
        assert_eq!(at("case 'Na|me':"), None);
        // In a string or a comment.
        assert_eq!(at("X = \"Texture'Pk|\";"), None);
        assert_eq!(at("// Texture'Pk|"), None);
    }
}
