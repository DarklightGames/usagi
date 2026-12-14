//! Completion of names in code: what the name being typed is of, found with
//! the lexer alone, since the text rarely parses while a name is half
//! typed. After a dot it's a member of what's before it (`A.`, `A.B[0].`,
//! `F().`, `Pawn(X).`, `class'Pawn'.default.`, `Super.`); otherwise any name
//! the code can use. The names are looked up on the lookups thread
//! (`classes.rs`), in the document's last tree and the project's classes.
//!
//! The last tree may be older than the text, and lack the locals and
//! arguments just written, so those the function the cursor is in declares
//! are read from the text here too.

use std::collections::HashSet;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use lsp_server::{RequestId, Response};
use lsp_types::{
    CompletionItem, CompletionItemKind, Documentation, InsertTextFormat, MarkupContent, MarkupKind,
    TextEdit,
};
use serde_json::{Value, json};
use usagi_core::ProgramResult;
use usagi_core::ast::{
    FunctionArgumentModifier, FunctionModifierType, FunctionTypeType, Identifier, PodType,
};
use usagi_core::lexer::{Token, TokenKind, lex};
use usagi_core::operators::Precedences;
use usagi_core::project::{ClassId, Declaration, Parent};
use usagi_core::project_lint;
use usagi_core::symbols::{
    ConstValue, Namespace, Operand, ScopeId, ScopeKind, SymbolKind, SymbolTable, TypeRef,
};
use usagi_core::typing::{self, Typed};

use crate::classes::{Classes, Current, Session};
use crate::document::Document;
use crate::edits::Edits;
use crate::navigation::{comment_above, declaration_extent, declaration_line};

/// A step from one value to another.
#[derive(Debug, Clone, PartialEq)]
pub enum Link {
    /// `.Name`: a variable.
    Member(Identifier),
    /// `.Name(...)`: what a function returns.
    Call(Identifier),
    /// `[...]`: an array's element.
    Index,
    /// `.default`: a class's (or an object's class's) defaults.
    Default,
    /// `.static`: a class's static functions.
    Static,
}

/// An expression before a dot: what it starts with (a name, `Self`, a call,
/// a cast or a class literal), and the steps after.
#[derive(Debug, Clone, PartialEq)]
pub struct Chain {
    pub head: Operand,
    pub links: Vec<Link>,
}

/// What the name being typed is of.
#[derive(Debug, Clone, PartialEq)]
pub enum Of {
    /// Nothing: any name the code can use.
    Scope,
    /// A member of a value: `A.`.
    Object(Chain),
    /// A variable's default: `default.` (the class's own), or a class's,
    /// `C.default.`.
    Default(Option<Chain>),
    /// A static function: `static.`, or a class's, `C.static.`.
    Static(Option<Chain>),
    /// A parent's function: `Super.`, or `Super(Class).`.
    Super(Option<String>),
    /// The class's function, not a state's: `Global.`.
    Global,
}

/// The name being typed at the cursor, and what it's of.
#[derive(Debug, Clone, PartialEq)]
pub struct Context {
    pub of: Of,
    /// The name, up to the cursor.
    pub partial: String,
    /// The bytes an item replaces: the whole name the cursor is in.
    pub replace: Range<usize>,
    /// The arguments and locals of the function the cursor is in, as the
    /// text declares them.
    pub locals: Vec<(Identifier, TypeRef)>,
}

fn is_trivia(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Whitespace | TokenKind::LineComment | TokenKind::BlockComment
    )
}

fn is_word(kind: TokenKind) -> bool {
    matches!(kind, TokenKind::Identifier | TokenKind::Keyword)
}

/// Whether the cursor at `offset` is in `token`'s text, where no name can
/// be typed: a comment, a string, a name, an object's path or a number.
fn is_inside(text: &str, token: &Token, offset: usize) -> bool {
    let span = &token.span;
    let inside = span.start < offset && offset < span.end;
    let at_end = span.start < offset && offset == span.end;
    let quoted = &text[span.clone()];
    let unclosed = |quote: char| quoted.len() == 1 || !quoted.ends_with(quote);
    match token.kind {
        TokenKind::LineComment | TokenKind::Directive | TokenKind::Number => inside || at_end,
        TokenKind::BlockComment => inside || (at_end && !quoted.ends_with("*/")),
        TokenKind::String => inside || (at_end && unclosed('"')),
        TokenKind::Name | TokenKind::ObjectPath => inside || (at_end && unclosed('\'')),
        _ => false,
    }
}

/// What the name at `offset` in `text` is of, if a name can be typed
/// there.
pub fn context(text: &str, offset: usize) -> Option<Context> {
    let tokens = lex(text);
    if tokens.iter().any(|t| is_inside(text, t, offset)) {
        return None;
    }
    let word = tokens
        .iter()
        .find(|t| is_word(t.kind) && t.span.start < offset && offset <= t.span.end);
    let (start, replace) = match word {
        Some(word) => (word.span.start, word.span.clone()),
        None => (offset, offset..offset),
    };
    let before: Vec<&Token> = (tokens.iter())
        .filter(|t| t.span.end <= start && !is_trivia(t.kind))
        .collect();
    let of = match before.split_last() {
        Some((dot, rest)) if &text[dot.span.clone()] == "." => receiver(text, rest)?,
        _ => Of::Scope,
    };
    Some(Context {
        of,
        partial: text[start..offset].to_string(),
        replace,
        locals: declared(text, &before),
    })
}

/// What the tokens before a dot are.
fn receiver(text: &str, tokens: &[&Token]) -> Option<Of> {
    let (last, rest) = tokens.split_last()?;
    let word = text[last.span.clone()].to_ascii_lowercase();
    let base = || dotted(text, rest).and_then(|base| chain(text, base));
    match word.as_str() {
        "default" => Some(Of::Default(base())),
        "static" => Some(Of::Static(base())),
        "super" => Some(Of::Super(None)),
        "global" => Some(Of::Global),
        ")" => {
            let open = matching(text, tokens, "(", ")")?;
            let callee = open.checked_sub(1).map(|i| &text[tokens[i].span.clone()]);
            if callee.is_some_and(|c| c.eq_ignore_ascii_case("super")) {
                let class = &tokens[open + 1..tokens.len() - 1];
                let class = (class.len() == 1).then(|| text[class[0].span.clone()].to_string());
                return Some(Of::Super(class));
            }
            chain(text, tokens).map(Of::Object)
        }
        _ => chain(text, tokens).map(Of::Object),
    }
}

/// The tokens before a dot that ends `tokens`, if it does.
fn dotted<'a, 't>(text: &str, tokens: &'a [&'t Token]) -> Option<&'a [&'t Token]> {
    let (dot, rest) = tokens.split_last()?;
    (&text[dot.span.clone()] == ".").then_some(rest)
}

/// Where the bracket that the last of `tokens` closes opens.
fn matching(text: &str, tokens: &[&Token], open: &str, close: &str) -> Option<usize> {
    let mut depth = 0;
    for (i, token) in tokens.iter().enumerate().rev() {
        let word = &text[token.span.clone()];
        if word == close {
            depth += 1;
        } else if word == open {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
    }
    None
}

/// The expression `tokens` are, as far as a member can be looked up in it.
fn chain(text: &str, tokens: &[&Token]) -> Option<Chain> {
    let (last, rest) = tokens.split_last()?;
    let word = &text[last.span.clone()];
    let then = |base: &[&Token], link: Link| {
        let mut chain = chain(text, base)?;
        chain.links.push(link);
        Some(chain)
    };
    let head = |head: Operand| {
        Some(Chain {
            head,
            links: Vec::new(),
        })
    };
    match last.kind {
        TokenKind::Punctuation if word == "]" => {
            let open = matching(text, tokens, "[", "]")?;
            then(&tokens[..open], Link::Index)
        }
        TokenKind::Punctuation if word == ")" => {
            let open = matching(text, tokens, "(", ")")?;
            let (callee, before) = tokens[..open].split_last()?;
            if !is_word(callee.kind) {
                return None;
            }
            let name = Identifier::new(&text[callee.span.clone()]);
            match dotted(text, before) {
                Some(base) => then(base, Link::Call(name)),
                None => head(Operand::Call(Box::new(Operand::Name(name)), Vec::new())),
            }
        }
        TokenKind::ObjectPath => {
            // `class'Pkg.Name'`, a `class<Name>`; `Texture'...'`, a texture.
            let (class, _) = rest.split_last()?;
            let class = &text[class.span.clone()];
            let path = word.trim_matches('\'');
            let name = Identifier::new(path.rsplit('.').next().unwrap_or(path));
            head(Operand::Cast(if class.eq_ignore_ascii_case("class") {
                TypeRef::Class(name)
            } else {
                TypeRef::Named(Identifier::new(class))
            }))
        }
        TokenKind::Identifier | TokenKind::Keyword => {
            let lower = word.to_ascii_lowercase();
            let link = match lower.as_str() {
                "default" => Link::Default,
                "static" => Link::Static,
                _ => Link::Member(Identifier::new(word)),
            };
            match (dotted(text, rest), link) {
                (Some(base), link) => then(base, link),
                // `default.X`: the class's own.
                (None, link @ (Link::Default | Link::Static)) => Some(Chain {
                    head: Operand::This,
                    links: vec![link],
                }),
                (None, _) if lower == "self" => head(Operand::This),
                (None, _) => head(Operand::Name(Identifier::new(word))),
            }
        }
        _ => None,
    }
}

/// The arguments and locals declared in the bodies of code `tokens` (those
/// before the cursor) are inside: the function the cursor is in.
fn declared(text: &str, tokens: &[&Token]) -> Vec<(Identifier, TypeRef)> {
    let word = |i: usize| text[tokens[i].span.clone()].to_ascii_lowercase();
    // Each open block's declarations, and the arguments of a function
    // whose body is next.
    let mut blocks: Vec<Vec<(Identifier, TypeRef)>> = Vec::new();
    let mut arguments = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        match word(i).as_str() {
            "{" => blocks.push(std::mem::take(&mut arguments)),
            "}" => {
                blocks.pop();
            }
            ";" => arguments.clear(),
            "function" | "event" | "delegate" => {
                let open = (i..tokens.len())
                    .take_while(|&j| !matches!(word(j).as_str(), ";" | "{" | "}"))
                    .find(|&j| word(j) == "(");
                if let Some(open) = open {
                    let close = (open..tokens.len())
                        .find(|&j| word(j) == ")")
                        .unwrap_or(tokens.len());
                    arguments = (tokens[open + 1..close].split(|t| &text[t.span.clone()] == ","))
                        .filter_map(|argument| argument_of(text, argument))
                        .collect();
                    i = close;
                }
            }
            "local" => {
                let end = (i..tokens.len())
                    .find(|&j| word(j) == ";")
                    .unwrap_or(tokens.len());
                if let Some(block) = blocks.last_mut() {
                    block.extend(locals(text, &tokens[i + 1..end]));
                }
                i = end;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    blocks.concat()
}

const ARGUMENT_MODIFIERS: &[&str] = &["optional", "out", "coerce", "skip", "const"];

/// An argument's name and type: `optional out Pawn P`, `int A[4]`.
fn argument_of(text: &str, tokens: &[&Token]) -> Option<(Identifier, TypeRef)> {
    let word = |t: &Token| text[t.span.clone()].to_ascii_lowercase();
    let start = (tokens.iter())
        .position(|t| !ARGUMENT_MODIFIERS.contains(&word(t).as_str()))
        .unwrap_or(tokens.len());
    let tokens = &tokens[start..];
    let end = (tokens.iter())
        .position(|t| word(t) == "[")
        .unwrap_or(tokens.len());
    let (name, type_) = tokens[..end].split_last()?;
    let (type_, _) = type_of(text, type_)?;
    is_word(name.kind).then(|| (Identifier::new(&text[name.span.clone()]), type_))
}

/// The names a `local` declaration declares, with their type: `local Pawn
/// A, B[2]`, after `local`.
fn locals(text: &str, tokens: &[&Token]) -> Vec<(Identifier, TypeRef)> {
    let Some((type_, used)) = type_of(text, tokens) else {
        return Vec::new();
    };
    (tokens[used..].split(|t| &text[t.span.clone()] == ","))
        .filter_map(|name| name.first().filter(|t| is_word(t.kind)))
        .map(|name| (Identifier::new(&text[name.span.clone()]), type_.clone()))
        .collect()
}

/// The type `tokens` start with, and how many tokens it is.
fn type_of(text: &str, tokens: &[&Token]) -> Option<(TypeRef, usize)> {
    let word = |i: usize| tokens.get(i).map(|t| &text[t.span.clone()]);
    let first = tokens.first().filter(|t| is_word(t.kind))?;
    let first = &text[first.span.clone()];
    let pod = match first.to_ascii_lowercase().as_str() {
        "byte" => Some(PodType::Byte),
        "int" => Some(PodType::Int),
        "float" => Some(PodType::Float),
        "string" => Some(PodType::String),
        "name" => Some(PodType::Name),
        "bool" => Some(PodType::Bool),
        _ => None,
    };
    let generic = word(1) == Some("<");
    match first.to_ascii_lowercase().as_str() {
        _ if pod.is_some() => pod.map(|pod| (TypeRef::Pod(pod), 1)),
        "class" if generic => {
            let name = word(2)?;
            (word(3) == Some(">")).then(|| (TypeRef::Class(Identifier::new(name)), 4))
        }
        "array" if generic => {
            let (inner, used) = type_of(text, &tokens[2..])?;
            (word(2 + used) == Some(">")).then(|| (TypeRef::Array(Box::new(inner)), 3 + used))
        }
        // `Class.Struct`.
        _ if word(1) == Some(".") && word(2).is_some() => {
            let name = format!("{first}.{}", word(2)?);
            Some((TypeRef::Named(Identifier::new(&name)), 3))
        }
        _ => Some((TypeRef::Named(Identifier::new(first)), 1)),
    }
}

/// A completion for the lookups thread to answer.
pub struct Complete {
    pub id: RequestId,
    pub path: Option<PathBuf>,
    /// The document's last tree and the text it was parsed from.
    pub tree: (Arc<ProgramResult>, Arc<str>),
    /// The edits since the tree.
    pub edits: Edits,
    /// The document's text as it is now, and the cursor's offset in it.
    pub text: String,
    pub offset: usize,
    pub context: Context,
    /// Whether the editor takes the range the items replace from the
    /// list's defaults (`itemDefaults.editRange`), rather than from each.
    pub defaults: bool,
}

/// What kind of members to list.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Want {
    /// An object's: its variables and functions.
    Object,
    /// Variables only: `default.`.
    Variables,
    /// Static functions only: `static.`.
    Statics,
    /// Functions only: `Super.`, `Global.`.
    Functions,
}

/// An item, before it's an LSP one.
struct Item {
    label: String,
    kind: CompletionItemKind,
    /// The line that declares it.
    detail: Option<String>,
    /// Its type, or what a function returns, as it's written.
    type_: Option<String>,
    /// The class that declares it.
    owner: Option<String>,
    /// The comments above its declaration.
    documentation: Option<String>,
    /// Locals first, then members, types, classes and keywords; members
    /// by how far up the chain they're declared.
    order: (u8, usize),
    /// A function: whether it has arguments.
    arguments: Option<bool>,
}

impl Item {
    fn plain(label: &str, kind: CompletionItemKind, group: u8) -> Item {
        Item {
            label: label.to_string(),
            kind,
            detail: None,
            type_: None,
            owner: None,
            documentation: None,
            order: (group, 0),
            arguments: None,
        }
    }
}

/// The words of the language a name can be, in code.
const WORDS: &[&str] = &[
    "Self", "Super", "Global", "default", "static", "None", "true", "false",
];

/// The answer to a completion of a name in code.
pub(crate) fn answer(
    classes: &mut Classes,
    job: Complete,
    roots: &[PathBuf],
    precedences: &Precedences,
) -> Response {
    let (result, text) = &job.tree;
    let current = Current {
        path: job.path.clone().unwrap_or_default(),
        tree: Some((&result.symbols, &result.comments, text)),
    };
    let scope = scope_at(&result.symbols, job.edits.backward_near(job.offset));
    let mut session = classes.session(roots, precedences, &current);
    let items = items(&mut session, scope, &job.context).unwrap_or_default();
    let now = Document::new(job.text, 0);
    let range = now.range(job.context.replace.clone());
    // A call whose parentheses are already written gets none.
    let parenthesised = now.text[job.context.replace.end..].starts_with('(');
    // The editor shows only the items whose labels have what's typed in
    // them, in order, and filters the list itself as more is typed.
    let typed = job.context.partial.to_lowercase();
    let matches = |label: &str| {
        let mut label = label.chars().map(|c| c.to_ascii_lowercase());
        typed.chars().all(|c| label.any(|l| l == c))
    };
    let mut seen = HashSet::new();
    let items: Vec<Item> = (items.into_iter())
        .filter(|item| matches(&item.label) && seen.insert(item.label.to_lowercase()))
        .collect();
    // What the items' details are, for `completionItem/resolve`: the list
    // itself is kept small.
    classes.completed.0 += 1;
    let generation = classes.completed.0;
    let mut details = Vec::with_capacity(items.len());
    let items: Vec<Value> = (items.into_iter().enumerate())
        .map(|(i, item)| {
            let (group, depth) = item.order;
            let snippet = item.arguments.filter(|_| !parenthesised).map(|arguments| {
                let inside = if arguments { "$0" } else { "" };
                format!("{}({inside})", item.label.replace('$', "\\$"))
            });
            let mut value = json!({
                "label": item.label,
                "kind": item.kind,
                "sortText": format!("{group}{depth:04}"),
                "data": [generation, i],
            });
            // The type follows the label, after a space, as the editor
            // shows the detail right against it; the class is on the right.
            let mut label = serde_json::Map::new();
            if let Some(type_) = item.type_ {
                label.insert("detail".into(), json!(format!(" {type_}")));
            }
            if let Some(owner) = item.owner {
                label.insert("description".into(), json!(owner));
            }
            if !label.is_empty() {
                value["labelDetails"] = Value::Object(label);
            }
            if snippet.is_some() {
                value["insertTextFormat"] = json!(InsertTextFormat::SNIPPET);
            }
            match (job.defaults, snippet) {
                (true, Some(snippet)) => value["textEditText"] = json!(snippet),
                (true, None) => {}
                (false, snippet) => {
                    let new_text = snippet.unwrap_or_else(|| item.label.clone());
                    value["textEdit"] = json!(TextEdit::new(range, new_text));
                }
            }
            details.push((item.detail, item.documentation));
            value
        })
        .collect();
    classes.completed.1 = details;
    let mut list = json!({ "isIncomplete": false, "items": items });
    if job.defaults {
        list["itemDefaults"] = json!({ "editRange": range });
    }
    Response::new_ok(job.id, list)
}

/// A completion item with its details filled in: the line that declares
/// it, and the comments above it. Those of an older list's items are gone.
pub(crate) fn resolve(classes: &Classes, id: RequestId, mut item: CompletionItem) -> Response {
    let data = item.data.take();
    let index = data.as_ref().and_then(|data| {
        let generation = data.get(0)?.as_u64()?;
        let index = data.get(1)?.as_u64()? as usize;
        (generation == classes.completed.0).then_some(index)
    });
    if let Some((detail, documentation)) = index.and_then(|i| classes.completed.1.get(i)) {
        item.detail = detail.clone();
        item.documentation = (documentation.clone().filter(|d| !d.is_empty())).map(|value| {
            Documentation::MarkupContent(MarkupContent {
                kind: MarkupKind::Markdown,
                value,
            })
        });
    }
    item.data = data;
    Response::new_ok(id, item)
}

/// The scope the code at `offset` (in the tree's text) is in: the
/// innermost function whose declaration holds it, or else the class's.
fn scope_at(table: &SymbolTable, offset: usize) -> ScopeId {
    let functions = table.scopes().filter_map(|(id, scope)| match scope.kind {
        ScopeKind::Function(function) => {
            let span = table.declaration_span(function)?;
            (span.start <= offset && offset < span.end).then_some((span.end - span.start, id))
        }
        _ => None,
    });
    let class = || {
        (table.scopes())
            .find(|(_, scope)| scope.kind == ScopeKind::Class)
            .expect("a table has its class's scope")
            .0
    };
    functions.min().map_or_else(class, |(_, id)| id)
}

/// The items for `context`, at `scope` of the document's class.
fn items(session: &mut Session, scope: ScopeId, context: &Context) -> Option<Vec<Item>> {
    let current = session.current_chain()?;
    let class_of = |session: &mut Session, chain: &Option<Chain>| match chain {
        None => session.current(),
        Some(chain) => {
            let typed = chain_type(session, scope, chain, &context.locals)?;
            class_typed(session, &typed)
        }
    };
    Some(match &context.of {
        Of::Scope => scope_items(session, current, scope, context),
        Of::Object(chain) => {
            let typed = chain_type(session, scope, chain, &context.locals)?;
            typed_items(session, &typed)
        }
        Of::Default(chain) => {
            let class = class_of(session, chain)?;
            class_items(session, class, Want::Variables)
        }
        Of::Static(chain) => {
            let class = class_of(session, chain)?;
            class_items(session, class, Want::Statics)
        }
        Of::Super(None) => match session.project.parent(current) {
            Parent::Class(parent) => class_items(session, *parent, Want::Functions),
            _ => Vec::new(),
        },
        Of::Super(Some(name)) => {
            let class = session.class(name)?;
            class_items(session, class, Want::Functions)
        }
        Of::Global => class_items(session, current, Want::Functions),
    })
}

/// The type of `chain`, at `scope` of the document's class, with the
/// classes it goes through loaded. A name the text declares as a local or
/// argument has the type the text gives it.
fn chain_type(
    session: &mut Session,
    scope: ScopeId,
    chain: &Chain,
    locals: &[(Identifier, TypeRef)],
) -> Option<Typed> {
    let head = match &chain.head {
        Operand::Name(name) => match locals.iter().rev().find(|(local, _)| local == name) {
            Some((_, type_)) => Operand::Cast(type_.clone()),
            None => chain.head.clone(),
        },
        head => head.clone(),
    };
    // Each step's type, so that the classes they name are loaded; the
    // project changes as they are, so the steps are taken again.
    for steps in 0..chain.links.len() {
        if let Some(typed) = walk(session, scope, &head, &chain.links[..steps]) {
            session.load_type(&typed);
        }
    }
    let typed = walk(session, scope, &head, &chain.links)?;
    session.load_type(&typed);
    walk(session, scope, &head, &chain.links)
}

/// The type of `head`, then each of `links`, in the project as it is.
fn walk(session: &mut Session, scope: ScopeId, head: &Operand, links: &[Link]) -> Option<Typed> {
    let mut typed = session.typed(scope, head)?;
    let project = &session.project;
    for link in links {
        typed = match link {
            Link::Member(name) => typing::member(project, &typed, Namespace::Value, name)?,
            Link::Call(name) => typing::member(project, &typed, Namespace::Function, name)?,
            Link::Index => typing::element(typed)?,
            Link::Default | Link::Static => match typed.type_ {
                TypeRef::Class(name) => Typed {
                    type_: TypeRef::Named(name),
                    ..typed
                },
                _ => typed,
            },
        };
    }
    Some(typed)
}

/// The class an object of type `typed` is, or that a `class<C>` names.
fn class_typed(session: &Session, typed: &Typed) -> Option<ClassId> {
    match &typed.type_ {
        TypeRef::Named(name) | TypeRef::Class(name) if !typed.static_array => {
            session.project.class_from(typed.class, name)
        }
        _ => None,
    }
}

/// The members of a value of type `typed`.
fn typed_items(session: &mut Session, typed: &Typed) -> Vec<Item> {
    if typed.static_array {
        return Vec::new();
    }
    match &typed.type_ {
        TypeRef::Array(_) => vec![
            Item {
                type_: Some("int".into()),
                ..Item::plain("Length", CompletionItemKind::FIELD, 1)
            },
            Item {
                arguments: Some(true),
                ..Item::plain("Insert", CompletionItemKind::METHOD, 1)
            },
            Item {
                arguments: Some(true),
                ..Item::plain("Remove", CompletionItemKind::METHOD, 1)
            },
        ],
        // A class: its defaults and static functions.
        TypeRef::Class(_) => vec![
            Item::plain("default", CompletionItemKind::KEYWORD, 0),
            Item::plain("static", CompletionItemKind::KEYWORD, 0),
        ],
        TypeRef::Named(name) => {
            if let Some(class) = session.project.class_from(typed.class, name) {
                return class_items(session, class, Want::Object);
            }
            let project = &session.project;
            let struct_ = project.resolve_type(typed.class, name).found();
            match struct_.filter(|s| project.symbol(*s).kind == SymbolKind::Struct) {
                Some(struct_) => (project.struct_members(struct_).into_iter())
                    .map(|(member, depth)| declared_item(session, member, 1, depth))
                    .collect(),
                None => Vec::new(),
            }
        }
        TypeRef::Pod(_) => Vec::new(),
    }
}

/// Whether `kind` is an operator, which is never named after a dot.
fn is_operator(kind: &SymbolKind) -> bool {
    matches!(kind, SymbolKind::Function { types, .. } if types.iter().any(|t| matches!(
        t,
        FunctionTypeType::Operator | FunctionTypeType::PreOperator | FunctionTypeType::PostOperator
    )))
}

/// The members of `class` that `want` asks for, that the document's class
/// can use.
fn class_items(session: &Session, class: ClassId, want: Want) -> Vec<Item> {
    let project = &session.project;
    let current = session.current();
    let mut found = Vec::new();
    if want != Want::Statics && want != Want::Functions {
        found.extend(
            project
                .members(class, Namespace::Value)
                .into_iter()
                .filter(|(d, _)| matches!(project.symbol(*d).kind, SymbolKind::Variable { .. })),
        );
    }
    if want != Want::Variables {
        found.extend(
            (project.members(class, Namespace::Function).into_iter()).filter(|(d, _)| {
                let kind = &project.symbol(*d).kind;
                let is_static = matches!(kind, SymbolKind::Function { modifiers, .. }
                    if modifiers.contains(&FunctionModifierType::Static));
                !is_operator(kind) && (want != Want::Statics || is_static)
            }),
        );
    }
    (found.into_iter())
        .filter(|(d, _)| current.is_none_or(|c| project.is_accessible(c, *d)))
        .map(|(d, depth)| declared_item(session, d, 1, depth))
        .collect()
}

/// Every name the code at `scope` can use: the function's locals and
/// arguments, the class's members, its types, the project's classes, and
/// the language's words.
fn scope_items(
    session: &Session,
    current: ClassId,
    scope: ScopeId,
    context: &Context,
) -> Vec<Item> {
    let project = &session.project;
    let table = project.table(current);
    // The function's declarations in the last tree, which say more than
    // the text's (`out`, a static array's size, the declaring line).
    let mut declared = Vec::new();
    let mut next = Some(scope);
    while let Some(id) = next {
        let s = table.scope(id);
        if s.kind == ScopeKind::Class {
            break;
        }
        declared.extend(
            (s.symbols().iter().copied())
                .filter(|&symbol| table.symbol(symbol).kind.namespace() != Namespace::Label),
        );
        next = s.parent;
    }
    // The text's locals and arguments, which the tree may not have yet, or
    // has with another type.
    let in_tree = |name: &Identifier, type_: &TypeRef| {
        declared.iter().any(|&symbol| {
            let symbol = table.symbol(symbol);
            symbol.name == *name
                && matches!(&symbol.kind, SymbolKind::Argument { type_: t, .. }
                    | SymbolKind::Local { type_: t, .. } if t == type_)
        })
    };
    let mut items: Vec<Item> = (context.locals.iter().rev())
        .filter(|(name, type_)| !in_tree(name, type_))
        .map(|(name, type_)| Item {
            detail: Some(format!("local {}", type_name(type_))),
            type_: Some(type_name(type_)),
            ..Item::plain(name.as_str(), CompletionItemKind::VARIABLE, 0)
        })
        .collect();
    for symbol in declared {
        let declaration = Declaration {
            class: current,
            symbol,
        };
        items.push(declared_item(session, declaration, 0, 0));
    }
    for (namespace, group) in [
        (Namespace::Value, 1),
        (Namespace::Function, 1),
        (Namespace::Type, 2),
    ] {
        for (d, depth) in project.members(current, namespace) {
            if !is_operator(&project.symbol(d).kind) && project.is_accessible(current, d) {
                items.push(declared_item(session, d, group, depth));
            }
        }
    }
    let mut classes: Vec<&PathBuf> = session
        .index
        .by_name
        .values()
        .flatten()
        .map(|(_, p)| p)
        .collect();
    classes.sort();
    for path in classes {
        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned());
        let package = crate::classes::package_of(path);
        items.push(Item {
            owner: package,
            ..Item::plain(&name.unwrap_or_default(), CompletionItemKind::CLASS, 3)
        });
    }
    items.extend(
        WORDS
            .iter()
            .map(|w| Item::plain(w, CompletionItemKind::KEYWORD, 4)),
    );
    items
}

/// An item for a declaration.
fn declared_item(session: &Session, declaration: Declaration, group: u8, depth: usize) -> Item {
    let project = &session.project;
    let symbol = project.symbol(declaration);
    let kind = match &symbol.kind {
        SymbolKind::Const { .. } => CompletionItemKind::CONSTANT,
        SymbolKind::Variable { .. } | SymbolKind::StructMember { .. } => CompletionItemKind::FIELD,
        SymbolKind::Argument { modifiers, .. }
            if modifiers.contains(&FunctionArgumentModifier::Out) =>
        {
            CompletionItemKind::REFERENCE
        }
        SymbolKind::Argument { .. } | SymbolKind::Local { .. } => CompletionItemKind::VARIABLE,
        SymbolKind::Enum => CompletionItemKind::ENUM,
        SymbolKind::EnumValue { .. } => CompletionItemKind::ENUM_MEMBER,
        SymbolKind::Struct => CompletionItemKind::STRUCT,
        SymbolKind::Function { types, .. } if types.contains(&FunctionTypeType::Delegate) => {
            CompletionItemKind::EVENT
        }
        // Operators, states and labels aren't listed.
        SymbolKind::Function { .. } | SymbolKind::State { .. } | SymbolKind::Label => {
            CompletionItemKind::METHOD
        }
    };
    let sized = |type_: &TypeRef, size: Option<String>| match size {
        Some(size) => format!("{}[{size}]", type_name(type_)),
        None => type_name(type_),
    };
    let type_ = match &symbol.kind {
        SymbolKind::Variable {
            type_,
            array_size,
            size_const,
            ..
        } => {
            let size = array_size.map(|n| n.to_string());
            Some(sized(
                type_,
                size.or(size_const.as_ref().map(|c| c.to_string())),
            ))
        }
        SymbolKind::Argument {
            type_, array_size, ..
        }
        | SymbolKind::Local { type_, array_size }
        | SymbolKind::StructMember { type_, array_size } => {
            Some(sized(type_, array_size.map(|n| n.to_string())))
        }
        SymbolKind::Const {
            value: ConstValue::Integer(_),
        } => Some("int".to_string()),
        SymbolKind::Const {
            value: ConstValue::Float(_),
        } => Some("float".to_string()),
        SymbolKind::EnumValue { enum_, .. } => {
            let table = project.table(declaration.class);
            Some(table.symbol(*enum_).name.to_string())
        }
        SymbolKind::Function { return_type, .. } => return_type.as_ref().map(type_name),
        _ => None,
    };
    let arguments = matches!(symbol.kind, SymbolKind::Function { .. })
        .then(|| !project_lint::argument_names(project, declaration).is_empty());
    let path = &project.origin(declaration.class).path;
    let text = session.text(path);
    let start = symbol.span.start;
    Item {
        label: symbol.name.to_string(),
        kind,
        detail: text.map(|(text, tokens, _)| declaration_line(text, tokens, start)),
        type_,
        owner: Some(project.name(declaration.class).to_string()),
        documentation: text.map(|(text, tokens, comments)| {
            comment_above(text, comments, declaration_extent(text, tokens, start).0)
        }),
        order: (group, depth),
        arguments,
    }
}

/// A type as it's written.
pub(crate) fn type_name(type_: &TypeRef) -> String {
    match type_ {
        TypeRef::Pod(pod) => format!("{pod:?}").to_lowercase(),
        TypeRef::Array(inner) => format!("array<{}>", type_name(inner)),
        TypeRef::Class(name) => format!("class<{}>", name.as_str()),
        TypeRef::Named(name) => name.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The context at the `|` in `text`.
    fn at(text: &str) -> Option<Context> {
        let offset = text.find('|').unwrap();
        context(&text.replace('|', ""), offset)
    }

    fn of(text: &str) -> Option<Of> {
        at(text).map(|c| c.of)
    }

    fn name(name: &str) -> Operand {
        Operand::Name(Identifier::new(name))
    }

    fn member(name: &str) -> Link {
        Link::Member(Identifier::new(name))
    }

    fn object(head: Operand, links: Vec<Link>) -> Option<Of> {
        Some(Of::Object(Chain { head, links }))
    }

    #[test]
    fn the_name_being_typed() {
        let context = at("  A = Fo|o;").unwrap();
        assert_eq!(context.of, Of::Scope);
        assert_eq!(context.partial, "Fo");
        assert_eq!(context.replace, 6..9);
        let context = at("  A = |;").unwrap();
        assert_eq!((context.partial.as_str(), context.replace), ("", 6..6));
        // A keyword is a name being typed too.
        assert_eq!(at("default|").unwrap().partial, "default");
    }

    #[test]
    fn no_names_in_comments_strings_names_or_numbers() {
        for text in [
            "// A.|",
            "/* A.| */",
            "/* A.|",
            "X = \"A.|",
            "X = \"A.|\";",
            "X = 'A|",
            "X = 'A|';",
            "X = Texture'A.|",
            "X = 1.|",
            "#exec A.|",
        ] {
            assert_eq!(at(text), None, "{text}");
        }
        // Just after one, a name can be typed.
        assert_eq!(of("X = \"A\"|"), Some(Of::Scope));
        assert_eq!(of("/* A */|"), Some(Of::Scope));
        assert_eq!(of("X = 'A'|"), Some(Of::Scope));
    }

    #[test]
    fn members_of_what_is_before_the_dot() {
        assert_eq!(of("A.|"), object(name("A"), vec![]));
        assert_eq!(of("A . /* B */ Fo|"), object(name("A"), vec![]));
        assert_eq!(of("Self.|"), object(Operand::This, vec![]));
        assert_eq!(
            of("A.B[C.D(1)].E.|"),
            object(name("A"), vec![member("B"), Link::Index, member("E")])
        );
        assert_eq!(
            of("A.F(X, G(Y)).|"),
            object(name("A"), vec![Link::Call(Identifier::new("F"))])
        );
        // A call or a cast.
        let call = Operand::Call(Box::new(name("Pawn")), Vec::new());
        assert_eq!(of("Pawn(Other).|"), object(call, vec![]));
        assert_eq!(
            of("class'Engine.Pawn'.|"),
            object(
                Operand::Cast(TypeRef::Class(Identifier::new("Pawn"))),
                vec![]
            )
        );
        assert_eq!(
            of("Texture'A.B'.|"),
            object(
                Operand::Cast(TypeRef::Named(Identifier::new("Texture"))),
                vec![]
            )
        );
        assert_eq!(
            of("A.default.B.|"),
            object(name("A"), vec![Link::Default, member("B")])
        );
        assert_eq!(
            of("default.B.|"),
            object(Operand::This, vec![Link::Default, member("B")])
        );
        assert_eq!(
            of("static.F().|"),
            object(
                Operand::This,
                vec![Link::Static, Link::Call(Identifier::new("F"))]
            )
        );
    }

    #[test]
    fn defaults_statics_and_parents() {
        assert_eq!(of("default.|"), Some(Of::Default(None)));
        assert_eq!(of("static.|"), Some(Of::Static(None)));
        let chain = Chain {
            head: name("C"),
            links: Vec::new(),
        };
        assert_eq!(of("C.default.|"), Some(Of::Default(Some(chain.clone()))));
        assert_eq!(of("C.static.|"), Some(Of::Static(Some(chain))));
        assert_eq!(of("Super.|"), Some(Of::Super(None)));
        assert_eq!(of("super(Actor).|"), Some(Of::Super(Some("Actor".into()))));
        assert_eq!(of("Global.|"), Some(Of::Global));
    }

    #[test]
    fn what_has_no_members() {
        for text in [
            ".|",
            "(A).|",
            "A].|",
            "3].|",
            "A)].|",
            "'Name'.|",
            "+.|",
            ").|",
            "(1).|",
            "A[0](1).|",
        ] {
            assert_eq!(at(text), None, "{text}");
        }
    }

    #[test]
    fn locals_and_arguments_from_the_text() {
        let text = "var int Outer;\n\
            function F(optional out Pawn P, int N[2], class<Actor> C, array<Foo> A, Pkg.S S)\n\
            {\n\
                local Bar B1, B2[3];\n\
                local array<class<Bar> > L;\n\
                local Broken;\n\
                local 3;\n\
                local\n\
                if (true) { }\n\
                |\n\
            }\n";
        let locals = at(text).unwrap().locals;
        let named = |n: &str| TypeRef::Named(Identifier::new(n));
        let expected = [
            ("P", named("Pawn")),
            ("N", TypeRef::Pod(PodType::Int)),
            ("C", TypeRef::Class(Identifier::new("Actor"))),
            ("A", TypeRef::Array(Box::new(named("Foo")))),
            ("S", named("Pkg.S")),
            ("B1", named("Bar")),
            ("B2", named("Bar")),
            (
                "L",
                TypeRef::Array(Box::new(TypeRef::Class(Identifier::new("Bar")))),
            ),
        ];
        let expected: Vec<_> = (expected.into_iter())
            .map(|(n, t)| (Identifier::new(n), t))
            .collect();
        assert_eq!(locals, expected);
        // Another function's aren't.
        let text = "function F(int A) { local int B; }\nfunction G() {\n|";
        assert_eq!(at(text).unwrap().locals, []);
        // A declaration with no body has none.
        let text = "function F(int A);\nfunction G() {\n|";
        assert_eq!(at(text).unwrap().locals, []);
        // Nor does a function whose arguments aren't closed yet.
        assert_eq!(at("function F(int A|").unwrap().locals, []);
        assert_eq!(at("function { |").unwrap().locals, []);
    }

    #[test]
    fn types_as_written() {
        let tokens = |text: &'static str| -> Option<(TypeRef, usize)> {
            let lexed = lex(text);
            let tokens: Vec<&Token> = lexed.iter().filter(|t| !is_trivia(t.kind)).collect();
            type_of(text, &tokens)
        };
        let types = [
            "byte",
            "float",
            "string",
            "name",
            "bool",
            "class",
            "class<",
            "class<A",
            "array<int",
            "array<",
            ";",
        ];
        let found: Vec<_> = types.iter().map(|text| tokens(text)).collect();
        assert_eq!(
            found,
            [
                Some((TypeRef::Pod(PodType::Byte), 1)),
                Some((TypeRef::Pod(PodType::Float), 1)),
                Some((TypeRef::Pod(PodType::String), 1)),
                Some((TypeRef::Pod(PodType::Name), 1)),
                Some((TypeRef::Pod(PodType::Bool), 1)),
                Some((TypeRef::Named(Identifier::new("class")), 1)),
                None,
                None,
                None,
                None,
                None,
            ]
        );
    }
}
