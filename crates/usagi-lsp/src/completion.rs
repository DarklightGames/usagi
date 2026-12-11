//! Where completion applies: inside an object's path (`Texture'Pkg.Gr`),
//! found with the lexer alone, so it works in a file the parser rejects
//! (see `docs/LANGUAGE_SERVER.md`); and the packages thread, which answers
//! completions there and hovers over an object's path.

use std::ops::Range;
use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;

use crossbeam_channel::{Receiver, Sender};
use lsp_server::{Message, RequestId, Response};
use lsp_types::{
    CompletionItem, CompletionItemKind, CompletionItemLabelDetails, CompletionList,
    CompletionTextEdit, Hover, HoverContents, MarkupContent, MarkupKind, Range as LspRange,
    TextEdit,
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

/// An object reference, written `Class'Package.Group.Name'`.
#[derive(Debug, PartialEq, Eq)]
pub struct Reference {
    /// The class before the quote, as written (`Texture`, `class`).
    pub class: String,
    /// The path, between the quotes.
    pub path: String,
    /// Where the path is.
    pub span: Range<usize>,
}

/// The object reference whose path the cursor at `offset` in `text` is
/// in: after its opening quote, and before its closing quote, if it has
/// one, or at it.
pub fn reference_at(text: &str, offset: usize) -> Option<Reference> {
    let (class, token, end) = path_at(text, offset)?;
    Some(Reference {
        class,
        path: text[token.start + 1..end].to_string(),
        span: token.start + 1..end,
    })
}

/// The class and path token of the object reference whose path `offset`
/// is in, and where the path ends: before the closing quote, if there's
/// one.
fn path_at(text: &str, offset: usize) -> Option<(String, Range<usize>, usize)> {
    let tokens = lex(text);
    let end = |t: &Range<usize>| {
        let closed = t.len() > 1 && text[t.clone()].ends_with('\'');
        if closed { t.end - 1 } else { t.end }
    };
    let i = tokens.iter().position(|t| {
        t.kind == TokenKind::ObjectPath && t.span.start < offset && offset <= end(&t.span)
    })?;
    let token = tokens[i].span.clone();
    let class = tokens[..i]
        .iter()
        .rev()
        .find(|t| t.kind != TokenKind::Whitespace)
        .expect("an object's path follows its class");
    let path_end = end(&token);
    Some((text[class.span.clone()].to_string(), token, path_end))
}

/// The object reference at `offset` in `text`, if the cursor is in one's
/// path: after its opening quote, and before its closing quote, if it has
/// one.
pub fn context(text: &str, offset: usize) -> Option<Context> {
    let (class, token, _) = path_at(text, offset)?;
    let typed = &text[token.start + 1..offset];
    let segment_start = typed
        .rfind('.')
        .map_or(token.start + 1, |dot| token.start + 2 + dot);
    let rest = &text[offset..token.end];
    let segment_end = offset + rest.find(['.', '\'']).unwrap_or(rest.len());
    let mut path: Vec<String> = typed.split('.').map(str::to_string).collect();
    let partial = path.pop().expect("split gives one part at least");
    Some(Context {
        class,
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

/// A hover over an object's path, for the packages thread to answer.
pub struct HoverJob {
    pub id: RequestId,
    /// The folder of the document, to find its game from.
    pub dir: Option<PathBuf>,
    pub reference: Reference,
    /// [`Reference::span`] in the document.
    pub range: LspRange,
}

/// What the packages thread does.
pub enum Work {
    Complete(Job),
    Hover(HoverJob),
}

/// Starts the thread that reads the games' packages and answers
/// completions and hovers over objects' paths. It runs until `jobs` is
/// closed.
pub fn spawn(
    jobs: Receiver<Work>,
    client: Sender<Message>,
    roots: Vec<PathBuf>,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("usagi-lsp-packages".to_string())
        .spawn(move || {
            let mut library = Library::default();
            let no_folder = || "this document isn't in a folder, so its game can't be found";
            while let Ok(work) = jobs.recv() {
                let dir = match &work {
                    Work::Complete(job) => job.dir.clone(),
                    Work::Hover(job) => job.dir.clone(),
                };
                let dir = dir.or_else(|| roots.first().cloned());
                let response = match work {
                    Work::Complete(job) => {
                        let found = match &dir {
                            None => Err(no_folder().to_string()),
                            Some(dir) => {
                                guarded(&mut library, |library| library.complete(dir, &job.context))
                            }
                        };
                        Response::new_ok(job.id.clone(), completion_list(&job, found))
                    }
                    Work::Hover(job) => {
                        let found = match &dir {
                            None => Ok(None),
                            Some(dir) => guarded(&mut library, |library| {
                                let (class, path) = (&job.reference.class, &job.reference.path);
                                Ok(crate::objects::hover(library, dir, class, path))
                            }),
                        };
                        let hover = found.ok().flatten().map(|markdown| Hover {
                            contents: HoverContents::Markup(MarkupContent {
                                kind: MarkupKind::Markdown,
                                value: markdown,
                            }),
                            range: Some(job.range),
                        });
                        Response::new_ok(job.id, hover)
                    }
                };
                let _ = client.send(response.into());
            }
        })
        .expect("the packages thread starts")
}

/// What `f` finds in `library`. Reading a package that's malformed in a
/// way nothing checks may panic: then the library starts over, as what it
/// read may be half-read.
fn guarded<T>(
    library: &mut Library,
    f: impl FnOnce(&mut Library) -> Result<T, String>,
) -> Result<T, String> {
    panic::catch_unwind(AssertUnwindSafe(|| f(library))).unwrap_or_else(|_| {
        *library = Library::default();
        Err("reading the game's packages failed".to_string())
    })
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

    /// The reference at the `|` in `text`: its class, its path and the
    /// text at its span.
    fn reference(text: &str) -> Option<(String, String, String)> {
        let offset = text.find('|').unwrap();
        let text = text.replace('|', "");
        reference_at(&text, offset).map(|r| (r.class, r.path, text[r.span].to_string()))
    }

    #[test]
    fn the_whole_path_the_cursor_is_in() {
        let brick = || {
            Some((
                "Texture".to_string(),
                "Pkg.Walls.Brick".to_string(),
                "Pkg.Walls.Brick".to_string(),
            ))
        };
        // A hover's position is the character it's over: not the quote,
        // but the path's first.
        assert_eq!(reference("X = Textur|e'Pkg.Walls.Brick';"), None);
        assert_eq!(reference("X = Texture|'Pkg.Walls.Brick';"), None);
        assert_eq!(reference("X = Texture'|Pkg.Walls.Brick';"), brick());
        assert_eq!(reference("X = Texture'Pkg.Walls.Brick|';"), brick());
        assert_eq!(reference("X = Texture'Pkg.Walls.Brick'|;"), None);
        // Unclosed, to the end of the line.
        assert_eq!(
            reference("X = Sound'A.|B\nY = 1;"),
            Some(("Sound".to_string(), "A.B".to_string(), "A.B".to_string()))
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
