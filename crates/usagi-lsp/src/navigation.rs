//! Hover, go-to-definition and references within a document, from its last
//! tree's symbol table.
//!
//! The tree may be older than the text: it's the last one that parsed. An
//! offset in the text as it is now is moved back through the edits since
//! (`Edits::backward`) to look it up, and the spans found are moved forward
//! again. A name an edit has touched since is left out, as its meaning may
//! have changed.

use std::ops::Range;
use std::sync::Arc;

use usagi_core::ProgramResult;
use usagi_core::ast::AstSpan;
use usagi_core::lexer::{Token, TokenKind, lex};
use usagi_core::symbols::{
    NameRole, Namespace, ReferenceKind, ScopeId, SymbolId, SymbolKind, SymbolTable, UnresolvedUse,
    WrittenName,
};

use crate::classes::Target;
use crate::edits::Edits;

/// A document's last tree, the text it was parsed from, its problems, and
/// the edits made to the document since.
pub struct Tree {
    pub result: Arc<ProgramResult>,
    pub text: Arc<str>,
    pub problems: Vec<usagi_core::ProgramError>,
    pub edits: Edits,
}

fn span(span: &AstSpan) -> Range<usize> {
    span.start..span.end.max(span.start)
}

impl Tree {
    /// The symbol named at `offset` in the text as it is now, by a
    /// reference to it or its declaration, and the name's span in the tree.
    /// The cursor may also be just after the name.
    fn symbol_at(&self, offset: usize) -> Option<(SymbolId, Range<usize>)> {
        let symbols = &self.result.symbols;
        let at = |offset: usize| {
            let offset = self.edits.backward(offset)?;
            if let Some(reference) = symbols.reference_at(offset) {
                return Some((reference.symbol, span(&reference.span)));
            }
            if let Some(id) = symbols.symbol_at(offset) {
                return Some((id, span(&symbols.symbol(id).span)));
            }
            let written = written_type_at(symbols, offset)?;
            let id = symbols.lookup(ScopeId::CLASS, Namespace::Type, &written.name)?;
            Some((id, span(&written.span)))
        };
        let (id, name) = at(offset).or_else(|| at(offset.checked_sub(1)?))?;
        // A name edited since isn't the one in the tree.
        self.edits.forward_span(name.clone())?;
        Some((id, name))
    }

    /// Where the symbol named at `offset` is declared, in the text as it is
    /// now.
    pub fn definition(&self, offset: usize) -> Option<Range<usize>> {
        let (id, _) = self.symbol_at(offset)?;
        self.edits
            .forward_span(span(&self.result.symbols.symbol(id).span))
    }

    /// The names of the symbol named at `offset` (its declaration first, if
    /// `declaration`), in the text as it is now.
    pub fn references(&self, offset: usize, declaration: bool) -> Vec<Range<usize>> {
        let Some((id, _)) = self.symbol_at(offset) else {
            return Vec::new();
        };
        let symbols = &self.result.symbols;
        let declared = declaration.then(|| span(&symbols.symbol(id).span));
        // A struct or enum is also named as a type in declarations.
        let written = (symbols.symbol(id).kind.namespace() == Namespace::Type)
            .then(|| {
                (symbols.written_names().iter())
                    .filter(|w| is_type_name(w))
                    .filter(|w| {
                        symbols.lookup(ScopeId::CLASS, Namespace::Type, &w.name) == Some(id)
                    })
                    .map(|w| span(&w.span))
            })
            .into_iter()
            .flatten();
        (declared.into_iter())
            .chain(symbols.references_to(id).map(|r| span(&r.span)))
            .chain(written)
            .filter_map(|name| self.edits.forward_span(name))
            .collect()
    }

    /// What the symbol named at `offset` is, as Markdown: the line it's
    /// declared on and the comments just above it. With the span of the
    /// name hovered, in the text as it is now.
    pub fn hover(&self, offset: usize) -> Option<(String, Range<usize>)> {
        let (id, name) = self.symbol_at(offset)?;
        let symbol = self.result.symbols.symbol(id);
        let markdown = describe(
            &self.text,
            &lex(&self.text),
            &self.result.comments,
            symbol.span.start,
            &symbol.kind,
            None,
        );
        Some((markdown, self.edits.forward_span(name)?))
    }

    /// The symbol that can be renamed at `offset`, and its name's span, or
    /// why there isn't one. A rename is made in the tree's text, so the
    /// document mustn't have changed since.
    fn renamable(&self, offset: usize) -> Result<(SymbolId, Range<usize>), String> {
        if !self.edits.is_empty() {
            return Err(
                "the document has changes the last parse hasn't seen: try again in a moment".into(),
            );
        }
        let (id, name) = self
            .symbol_at(offset)
            .ok_or("there's no name to rename here")?;
        match &self.result.symbols.symbol(id).kind {
            SymbolKind::Local { .. } | SymbolKind::Argument { .. } => Ok((id, name)),
            other => Err(format!("renaming a {} isn't supported yet", kind(other))),
        }
    }

    /// Whether the name at `offset` is a local or an argument, which the
    /// tree alone can rename.
    pub fn is_local_at(&self, offset: usize) -> bool {
        self.symbol_at(offset).is_some_and(|(id, _)| {
            matches!(
                self.result.symbols.symbol(id).kind,
                SymbolKind::Local { .. } | SymbolKind::Argument { .. }
            )
        })
    }

    /// The name at `offset` that can be renamed, with its span.
    pub fn prepare_rename(&self, offset: usize) -> Result<(String, Range<usize>), String> {
        let (_, name) = self.renamable(offset)?;
        Ok((self.text[name.clone()].to_string(), name))
    }

    /// The spans to replace with `new_name` to rename the symbol at `offset`:
    /// its declaration and every use. Refused if the new name isn't one, or
    /// is declared in the same scope, or would be taken for another name
    /// used where the symbol is visible.
    pub fn rename(&self, offset: usize, new_name: &str) -> Result<Vec<Range<usize>>, String> {
        let (id, _) = self.renamable(offset)?;
        check_name(new_name)?;
        let symbols = &self.result.symbols;
        let symbol = symbols.symbol(id);
        let spans = || {
            std::iter::once(span(&symbol.span))
                .chain(symbols.references_to(id).map(|r| span(&r.span)))
        };
        // Another case of the same name is the same name.
        if symbol.name.as_str().eq_ignore_ascii_case(new_name) {
            return Ok(spans().collect());
        }
        let new = usagi_core::ast::Identifier::new(new_name);
        if !symbols
            .scope(symbol.scope)
            .declarations(Namespace::Value, &new)
            .is_empty()
        {
            return Err(format!("`{new_name}` is already declared here"));
        }
        // Where the symbol is visible, `new_name` would mean it.
        let visible = |scope: usagi_core::symbols::ScopeId| {
            let mut scope = Some(scope);
            while let Some(s) = scope {
                if s == symbol.scope {
                    return true;
                }
                scope = symbols.scope(s).parent;
            }
            false
        };
        let captured = symbols
            .references()
            .iter()
            .filter(|r| r.symbol != id && visible(r.scope))
            .map(|r| (&r.text, &r.span))
            .chain(
                (symbols.unresolved_uses().iter())
                    .filter(|u| visible(u.scope))
                    .map(|u| (&u.name.string, &u.span)),
            )
            .find(|(text, _)| text.eq_ignore_ascii_case(new_name));
        if let Some((_, at)) = captured {
            return Err(format!(
                "`{new_name}` is used here for another name, which the renamed one would be taken for: {}",
                &self.text[span(at)]
            ));
        }
        Ok(spans().collect())
    }

    /// The declaration, on one line, of the function the name at `offset`
    /// names, if the file declares it: for signature help.
    pub fn signature(&self, offset: usize) -> Option<String> {
        let (id, _) = self.symbol_at(offset)?;
        let symbol = self.result.symbols.symbol(id);
        matches!(symbol.kind, SymbolKind::Function { .. }).then(|| {
            let tokens = lex(&self.text);
            crate::signature::label(&declaration_line(&self.text, &tokens, symbol.span.start))
        })
    }

    /// What the name at `offset` may be that the file's table doesn't
    /// resolve (an inherited name, or another object's member), and the
    /// name's span in the text as it is now.
    pub fn target_at(&self, offset: usize) -> Option<(Target, Range<usize>)> {
        let symbols = &self.result.symbols;
        let contains = |s: &AstSpan, offset: usize| s.start <= offset && offset < s.end;
        let at = |offset: usize| {
            let offset = self.edits.backward(offset)?;
            let defaults = default_uses(symbols);
            if let Some(used) = (symbols.unresolved_uses().iter().chain(&defaults))
                .find(|u| contains(&u.span, offset))
            {
                return Some((Target::Use(used.clone()), span(&used.span)));
            }
            if let Some(member) =
                (symbols.default_members().iter()).find(|m| contains(&m.span, offset))
            {
                return Some((Target::Default(member.clone()), span(&member.span)));
            }
            if let Some(member) = (symbols.member_uses().iter()).find(|m| contains(&m.span, offset))
            {
                return Some((Target::Member(member.clone()), span(&member.span)));
            }
            // A type the file doesn't declare: an inherited struct or enum,
            // or else a class.
            let written = written_type_at(symbols, offset)?;
            let used = UnresolvedUse {
                name: written.name.clone(),
                span: written.span,
                scope: ScopeId::CLASS,
                namespaces: vec![Namespace::Type],
                kind: ReferenceKind::Name,
                instance: false,
            };
            Some((Target::Use(used), span(&written.span)))
        };
        let (target, name) = at(offset).or_else(|| at(offset.checked_sub(1)?))?;
        Some((target, self.edits.forward_span(name)?))
    }
}

/// Whether a name written in a declaration is a struct or enum named
/// alone (not `Class.Name`), as a type or a struct's parent.
fn is_type_name(written: &WrittenName) -> bool {
    matches!(written.role, NameRole::Type | NameRole::StructParent)
        && !written.name.as_str().contains('.')
}

/// The type named alone in a declaration at `offset`.
fn written_type_at(symbols: &SymbolTable, offset: usize) -> Option<&WrittenName> {
    (symbols.written_names().iter())
        .find(|w| is_type_name(w) && w.span.start <= offset && offset < w.span.end)
}

/// Whether `name` can be a name to rename to: a word that isn't one the
/// language gives a meaning to.
pub fn check_name(name: &str) -> Result<(), String> {
    let mut chars = name.chars();
    let valid = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !valid {
        return Err(format!("`{name}` isn't a name"));
    }
    const WORDS: &[&str] = &[
        "bool",
        "byte",
        "float",
        "int",
        "name",
        "pointer",
        "string",
        "self",
        "super",
        "default",
        "static",
        "global",
        "arraycount",
    ];
    if usagi_core::lexer::is_keyword(name) || WORDS.iter().any(|w| w.eq_ignore_ascii_case(name)) {
        return Err(format!("`{name}` is a keyword"));
    }
    Ok(())
}

/// The properties `defaultproperties` assigns that the file doesn't declare,
/// as the names a class may inherit, as names used in code are.
pub fn default_uses(
    symbols: &usagi_core::symbols::SymbolTable,
) -> Vec<usagi_core::symbols::UnresolvedUse> {
    (symbols.unresolved_default_properties().iter())
        .map(|property| UnresolvedUse {
            name: property.name.clone(),
            span: property.span,
            scope: ScopeId::CLASS,
            namespaces: vec![Namespace::Value],
            kind: ReferenceKind::DefaultProperty,
            instance: false,
        })
        .collect()
}

/// The identifier at `offset` in `text`, or just before it, as a class it
/// may name, or after `Class.`, a struct or enum declared in the class; or
/// the class a class literal names (`class'Pkg.Name'`); with its span.
pub fn word_at(text: &str, offset: usize) -> Option<(Target, Range<usize>)> {
    use usagi_core::lexer::TokenKind;
    let tokens = usagi_core::lexer::lex(text);
    let i = tokens.iter().position(|t| {
        matches!(t.kind, TokenKind::Identifier | TokenKind::ObjectPath)
            && t.span.start <= offset
            && offset <= t.span.end
    })?;
    let token = &tokens[i];
    if token.kind == TokenKind::ObjectPath {
        // `class'Pkg.Name'`: the class `Name`, by the last segment of its
        // path. Other objects' paths aren't classes.
        let before = tokens[..i]
            .iter()
            .rev()
            .find(|t| t.kind != TokenKind::Whitespace)?;
        if !text[before.span.clone()].eq_ignore_ascii_case("class") {
            return None;
        }
        let quoted = &text[token.span.clone()];
        let closed = quoted.len() > 1 && quoted.ends_with('\'');
        let path = token.span.start + 1..token.span.end - usize::from(closed);
        // Only the last segment is the class; the ones before it name
        // packages and groups, which aren't navigated to.
        let start = path.start + text[path.clone()].rfind('.').map_or(0, |dot| dot + 1);
        if offset < start {
            return None;
        }
        let name = start..path.end;
        return Some((Target::Class(text[name.clone()].to_string()), name));
    }
    let qualified = i >= 2
        && tokens[i - 2].kind == TokenKind::Identifier
        && &text[tokens[i - 1].span.clone()] == ".";
    if qualified {
        let target = Target::Type {
            class: text[tokens[i - 2].span.clone()].to_string(),
            name: text[token.span.clone()].to_string(),
        };
        return Some((target, token.span.clone()));
    }
    Some((
        Target::Class(text[token.span.clone()].to_string()),
        token.span.clone(),
    ))
}

/// The declaration in `text` that has a name at `start`, as Markdown, with
/// what it is (`kind`) and the comments just above it.
pub fn describe_line(
    text: &str,
    tokens: &[Token],
    comments: &[Range<usize>],
    start: usize,
    kind: &str,
) -> String {
    let (begin, _) = declaration_extent(text, tokens, start);
    let declaration = declaration_text(text, tokens, start);
    let mut markdown = format!("```unrealscript\n{declaration}\n```\n*{kind}*");
    let comment = comment_above(text, comments, begin);
    if !comment.is_empty() {
        markdown.push_str("\n\n---\n\n");
        markdown.push_str(&comment);
    }
    markdown
}

/// Where the declaration with a name at `start` begins (the start of its
/// first line) and ends: the lines it's written on, from the first line of
/// its modifiers to the `;` that ends it or the `{` that opens its body.
/// `tokens` are the text's, as [`lex`] gives them.
pub fn declaration_extent(text: &str, tokens: &[Token], start: usize) -> (usize, usize) {
    let line_start = |at: usize| text[..at].rfind('\n').map_or(0, |i| i + 1);
    let line_end = |at: usize| text[at..].find('\n').map_or(text.len(), |i| at + i);
    let significant = |kind: TokenKind| {
        !matches!(
            kind,
            TokenKind::Whitespace | TokenKind::LineComment | TokenKind::BlockComment
        )
    };
    let boundary = |range: &Range<usize>| matches!(&text[range.clone()], ";" | "{" | "}" | ",");

    // Back over the lines before the name's that the declaration goes on
    // from: those whose last token doesn't end something.
    let mut begin = line_start(start);
    loop {
        let before = tokens[..tokens.partition_point(|t| t.span.end <= begin)]
            .iter()
            .rev()
            .find(|t| significant(t.kind));
        match before {
            Some(token)
                if token.kind != TokenKind::Directive
                    && !(token.kind == TokenKind::Punctuation && boundary(&token.span)) =>
            {
                begin = line_start(token.span.start);
            }
            _ => break,
        }
    }

    // Forward to where it ends.
    let mut depth = 0i32;
    let mut end = line_end(start);
    let limit = begin
        + text[begin..]
            .lines()
            .take(40)
            .map(|l| l.len() + 1)
            .sum::<usize>();
    let from = tokens.partition_point(|t| t.span.start < begin);
    for token in &tokens[from..] {
        if token.span.start >= limit {
            break;
        }
        // What ends the declaration comes after its name.
        if token.kind != TokenKind::Punctuation {
            continue;
        }
        match &text[token.span.clone()] {
            ";" | "{" | "}" if token.span.start < start => {}
            "(" => depth += 1,
            ")" => depth -= 1,
            ";" if depth <= 0 => {
                end = token.span.end;
                break;
            }
            "{" if depth <= 0 => {
                let rest = line_end(token.span.end);
                let after = tokens.partition_point(|t| t.span.start < token.span.end);
                let opens_body = tokens[after..]
                    .iter()
                    .take_while(|t| t.span.start < rest)
                    .all(|t| !significant(t.kind));
                end = if opens_body { token.span.start } else { rest };
                break;
            }
            "}" if depth <= 0 && token.span.start > start => {
                end = token.span.start;
                break;
            }
            _ => {}
        }
    }
    (begin, end.max(start))
}

/// The declaration with a name at `start`, as written over its lines (see
/// [`declaration_extent`]), without the indentation they share.
pub fn declaration_text(text: &str, tokens: &[Token], start: usize) -> String {
    // One value, not the whole enum.
    if let Some(value) = enum_value(text, tokens, start) {
        return value;
    }
    // One parameter, not the whole list it's in.
    if let Some(parameter) = parameter(text, tokens, start) {
        return parameter;
    }
    let (begin, end) = declaration_extent(text, tokens, start);
    let indent = text[begin..]
        .find(|c: char| !c.is_whitespace() || c == '\n')
        .unwrap_or(0);
    let indent = &text[begin..begin + indent];
    let lines: Vec<&str> = text[begin..end]
        .lines()
        .map(|line| {
            line.strip_prefix(indent)
                .unwrap_or(line.trim_start())
                .trim_end()
        })
        .collect();
    lines.join("\n").trim().to_string()
}

/// The value with a name at `start`, if it's in an enum's braces: its name,
/// up to the `,` or `}` after it.
fn enum_value(text: &str, tokens: &[Token], start: usize) -> Option<String> {
    let significant = |t: &&Token| {
        !matches!(
            t.kind,
            TokenKind::Whitespace | TokenKind::LineComment | TokenKind::BlockComment
        )
    };
    let at = tokens.partition_point(|t| t.span.start < start);
    let name = tokens
        .get(at)
        .filter(|t| t.span.start == start && significant(t))?;
    let word = |t: &Token| &text[t.span.clone()];
    // The name follows the `{` or a `,`, and the braces are an enum's.
    let mut before = tokens[..at].iter().rev().filter(significant).peekable();
    if !matches!(word(before.peek()?), "{" | ",") {
        return None;
    }
    let mut depth = 0;
    before.find(|t| match word(t) {
        "}" => {
            depth += 1;
            false
        }
        "{" if depth > 0 => {
            depth -= 1;
            false
        }
        "{" => true,
        _ => false,
    })?;
    // `enum Name {`.
    if !word(before.nth(1)?).eq_ignore_ascii_case("enum") {
        return None;
    }
    let mut last = name;
    for token in tokens[at..].iter().filter(significant) {
        if matches!(word(token), "," | "}") {
            break;
        }
        last = token;
    }
    Some(text[start..last.span.end].trim().to_string())
}

/// The parameter with a name at `start`, if it's in a parentheses (a
/// function's arguments): the words from after the `(` or `,` before it to
/// the `,` or `)` after it, on one line, with no comments.
fn parameter(text: &str, tokens: &[Token], start: usize) -> Option<String> {
    let at = tokens.partition_point(|t| t.span.start < start);
    if at == tokens.len() {
        return None;
    }
    let mark = |i: usize| {
        (tokens[i].kind == TokenKind::Punctuation).then(|| &text[tokens[i].span.clone()])
    };
    // Back to the `(` it's in, over parentheses closed since; the nearest
    // `,` on the way, if any, is where it begins.
    let mut depth = 0;
    let mut first = None;
    for i in (0..at).rev() {
        match mark(i) {
            Some(")") => depth += 1,
            Some("(") if depth > 0 => depth -= 1,
            Some("(") => {
                first.get_or_insert(i + 1);
                break;
            }
            Some(",") if depth == 0 => {
                first.get_or_insert(i + 1);
            }
            Some(";" | "{" | "}") => return None,
            _ => {}
        }
        if i == 0 {
            return None;
        }
    }
    let first = first?;
    // Forward to the `,` or `)` that ends it.
    let mut depth = 0;
    let mut last = tokens.len();
    for i in at..tokens.len() {
        match mark(i) {
            Some("(") => depth += 1,
            Some(")") if depth > 0 => depth -= 1,
            Some(")" | ",") if depth == 0 => {
                last = i;
                break;
            }
            Some(";" | "{" | "}") => return None,
            _ => {}
        }
    }
    let words: Vec<&str> = tokens[first..last]
        .iter()
        .filter(|t| !matches!(t.kind, TokenKind::LineComment | TokenKind::BlockComment))
        .map(|t| &text[t.span.clone()])
        .collect();
    Some(
        words
            .join("")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// [`declaration_text`] on one line, for a completion's detail.
pub fn declaration_line(text: &str, tokens: &[Token], start: usize) -> String {
    let text = declaration_text(text, tokens, start);
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What a symbol declared at `start` is, as Markdown (see [`describe_line`]):
/// in `owner`, if it's another class's.
pub fn describe(
    text: &str,
    tokens: &[Token],
    comments: &[Range<usize>],
    start: usize,
    symbol: &SymbolKind,
    owner: Option<&str>,
) -> String {
    let what = match owner {
        Some(owner) => format!("{} in {owner}", kind(symbol)),
        None => kind(symbol).to_string(),
    };
    describe_line(text, tokens, comments, start, &what)
}

/// The text of the comments just above the line starting at `start`,
/// with only whitespace between them and it.
pub fn comment_above(text: &str, comments: &[Range<usize>], start: usize) -> String {
    let mut end = start;
    let mut found: Vec<&str> = Vec::new();
    // Those that end by `start`; they're in order.
    let before = comments.partition_point(|c| c.end <= start);
    for comment in comments[..before].iter().rev() {
        // Only whitespace between it and what's below it, and it starts its
        // own line: not the comment at the end of the line above.
        let line_start = text[..comment.start].rfind('\n').map_or(0, |i| i + 1);
        let own_line = text[line_start..comment.start].trim().is_empty();
        // Not a blank line between: a comment apart from a declaration isn't
        // about it.
        let gap = &text[comment.end..end];
        if !gap.trim().is_empty() || gap.matches('\n').count() > 1 || !own_line {
            break;
        }
        found.push(&text[comment.clone()]);
        end = comment.start;
    }
    found.reverse();
    let lines = found.iter().flat_map(|comment| {
        let body = comment
            .strip_prefix("/*")
            .and_then(|c| c.strip_suffix("*/"))
            .unwrap_or(comment);
        body.lines().map(|line| {
            let line = line.trim();
            line.trim_start_matches('/').trim_start_matches('*').trim()
        })
    });
    // Not the rules some comments are boxed in (`-----`, `=====`).
    let rule = |line: &&str| !line.is_empty() && line.chars().all(|c| "-=*/#~_ ".contains(c));
    let lines: Vec<&str> = lines.filter(|line| !rule(line)).collect();
    lines.join("\n").trim().to_string()
}

fn kind(kind: &SymbolKind) -> &'static str {
    match kind {
        SymbolKind::Const { .. } => "const",
        SymbolKind::Variable { .. } => "variable",
        SymbolKind::Argument { .. } => "argument",
        SymbolKind::Local { .. } => "local",
        SymbolKind::Enum => "enum",
        SymbolKind::EnumValue { .. } => "enum value",
        SymbolKind::Struct => "struct",
        SymbolKind::StructMember { .. } => "struct member",
        SymbolKind::Function { .. } => "function",
        SymbolKind::State { .. } => "state",
        SymbolKind::Label => "label",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = "class Foo extends Actor;

var int Calm; // Not about the next one.
//=====
// How hurt it is.
//-----
var int Pain;

/** Hurts it. */
function Hurt(int Amount)
{
    local int Left;
    Left = Pain - Amount;
    Pain = Left;
}
";

    fn tree() -> Tree {
        Tree {
            result: Arc::new(usagi_core::parse_program(SOURCE).unwrap()),
            text: SOURCE.into(),
            problems: Vec::new(),
            edits: Edits::default(),
        }
    }

    /// The offset of the `n`th `needle` in the source, plus `plus`.
    fn at(needle: &str, n: usize, plus: usize) -> usize {
        SOURCE.match_indices(needle).nth(n).unwrap().0 + plus
    }

    fn texts(ranges: &[Range<usize>], text: &str) -> Vec<String> {
        ranges.iter().map(|r| text[r.clone()].to_string()).collect()
    }

    #[test]
    fn definitions_and_references() {
        let tree = tree();
        let declared = at("Pain", 0, 0);
        // From a use, its start or just after it, and from the declaration.
        for offset in [at("Pain", 1, 0), at("Pain", 2, 4), declared + 1] {
            assert_eq!(tree.definition(offset), Some(declared..declared + 4));
        }
        let all = tree.references(at("Pain", 1, 0), true);
        assert_eq!(all[0], declared..declared + 4);
        assert_eq!(texts(&all, SOURCE), vec!["Pain"; 3]);
        assert_eq!(tree.references(at("Pain", 1, 0), false).len(), 2);
        // Nothing named there.
        assert_eq!(tree.definition(at("= Left", 0, 0)), None);
        assert!(tree.references(0, true).is_empty());
    }

    #[test]
    fn structs_and_enums_named_as_types() {
        let text = "class Foo extends Actor;
struct S { var int X; };
struct T extends S { var E Y; };
enum E { A, B };
var S MyS;
var array<E> Es;
var EPhysics P;
var Actor.EDrawType D;
function S F(S a) { local E e; }
";
        let tree = Tree {
            result: Arc::new(usagi_core::parse_program(text).unwrap()),
            text: text.into(),
            problems: Vec::new(),
            edits: Edits::default(),
        };
        let at = |needle: &str, plus: usize| text.find(needle).unwrap() + plus;
        let s = at("S {", 0);
        let e = at("E {", 0);
        for offset in [
            at("var S", 4),
            at("extends S", 8),
            at("function S", 9),
            at("(S a", 1),
        ] {
            assert_eq!(tree.definition(offset), Some(s..s + 1), "{offset}");
        }
        for offset in [at("var E", 4), at("<E>", 1), at("local E", 6)] {
            assert_eq!(tree.definition(offset), Some(e..e + 1), "{offset}");
        }
        // Its declaration, then where declarations name it.
        let all = tree.references(at("var S", 4), true);
        assert_eq!(all[0], s..s + 1);
        assert_eq!(texts(&all, text), vec!["S"; 5]);
        assert!(tree.hover(at("local E", 6)).is_some());
        // An inherited one is left to the project's source, as a type.
        let p = at("EPhysics", 0);
        assert_eq!(tree.definition(p), None);
        let Some((Target::Use(used), name)) = tree.target_at(p) else {
            panic!("no target");
        };
        assert_eq!(used.namespaces, vec![Namespace::Type]);
        assert_eq!(name, p..p + "EPhysics".len());
        // A qualified one is left to the words around it.
        assert!(tree.target_at(at("EDrawType", 0)).is_none());
        assert!(tree.definition(at("EDrawType", 0)).is_none());
    }

    #[test]
    fn hover_shows_the_declaration_and_its_comment() {
        let tree = tree();
        let (markdown, name) = tree.hover(at("Pain", 1, 2)).unwrap();
        assert_eq!(
            markdown,
            "```unrealscript\nvar int Pain;\n```\n*variable*\n\n---\n\nHow hurt it is."
        );
        assert_eq!(name, at("Pain", 1, 0)..at("Pain", 1, 4));
        let (markdown, _) = tree.hover(at("Amount;", 0, 0)).unwrap();
        assert!(
            markdown
                .starts_with("```unrealscript\nint Amount\n```\n*argument*\n\n---\n\nHurts it."),
            "{markdown}"
        );
        let (markdown, _) = tree.hover(at("Left =", 0, 0)).unwrap();
        assert_eq!(markdown, "```unrealscript\nlocal int Left;\n```\n*local*");
    }

    #[test]
    fn a_comment_apart_from_a_declaration_isnt_its_documentation() {
        let text =
            "// Far.\n\n// Near.\nvar int A;\n\n// Alone.\n\nvar int B;\n// a\n\n// b\nvar int C;";
        let comments = usagi_core::source::comment_ranges(text);
        let above = |name: &str| {
            let start = text.find(name).unwrap();
            comment_above(
                text,
                &comments,
                declaration_extent(text, &lex(text), start).0,
            )
        };
        assert_eq!(above("A;"), "Near.");
        assert_eq!(above("B;"), "");
        assert_eq!(above("C;"), "b");
    }

    #[test]
    fn declarations_over_several_lines() {
        let text = "class Foo extends Actor;

/** Hurts. */
static final function int
    Hurt(int Amount,
         optional float Scale)
{
    local int Left;
}

var() config
    int Calm, // Quiet.
    Pain;

struct S { var int X; };
enum E
{
    A,
    B
};
";
        let at = |needle: &str| text.find(needle).unwrap();
        assert_eq!(
            declaration_text(text, &lex(text), at("Hurt(")),
            "static final function int\n    Hurt(int Amount,\n         optional float Scale)"
        );
        assert_eq!(
            declaration_line(text, &lex(text), at("Hurt(")),
            "static final function int Hurt(int Amount, optional float Scale)"
        );
        assert_eq!(
            declaration_text(text, &lex(text), at("Left")),
            "local int Left;"
        );
        // An argument is shown alone, whichever line it's on.
        assert_eq!(
            declaration_text(text, &lex(text), at("Amount")),
            "int Amount"
        );
        assert_eq!(
            declaration_text(text, &lex(text), at("Scale")),
            "optional float Scale"
        );
        assert_eq!(
            declaration_text(text, &lex(text), at("Calm")),
            "var() config\n    int Calm, // Quiet.\n    Pain;"
        );
        assert_eq!(
            declaration_text(text, &lex(text), at("S {")),
            "struct S { var int X; };"
        );
        assert_eq!(declaration_text(text, &lex(text), at("B\n")), "B");
        let comments = usagi_core::source::comment_ranges(text);
        let markdown = describe_line(text, &lex(text), &comments, at("Hurt("), "function");
        assert!(markdown.ends_with("---\n\nHurts."), "{markdown}");
        let text = "function F(out int A, // First.\n    /* x */ coerce string B,\n    int C);";
        let at = |needle: &str| text.find(needle).unwrap();
        assert_eq!(declaration_text(text, &lex(text), at("A,")), "out int A");
        assert_eq!(
            declaration_text(text, &lex(text), at("B,")),
            "coerce string B"
        );
        assert_eq!(declaration_text(text, &lex(text), at("C)")), "int C");
        let text = "var(Group) int Calm;";
        assert_eq!(
            declaration_text(text, &lex(text), text.find("Calm").unwrap()),
            text
        );
        let text = "var int Calm";
        assert_eq!(declaration_text(text, &lex(text), 8), text);
    }

    #[test]
    fn class_references_navigate_by_segment() {
        let text = "x = class'Foo.Bar';";
        let at = |n: &str| text.find(n).unwrap();
        let (target, name) = word_at(text, at("Bar") + 1).unwrap();
        assert!(matches!(target, Target::Class(ref c) if c == "Bar"));
        assert_eq!(&text[name], "Bar");
        assert!(word_at(text, at("Foo") + 1).is_none());
        assert!(word_at(text, at("Foo.")).is_none());
        assert!(word_at(text, at("'Foo")).is_none());
    }

    #[test]
    fn locals_and_arguments_are_renamed_with_every_use() {
        let tree = tree();
        let at_left = at("Left", 0, 1);
        let (name, span) = tree.prepare_rename(at_left).unwrap();
        assert_eq!(
            (name.as_str(), span),
            ("Left", at("Left", 0, 0)..at("Left", 0, 4))
        );
        let spans = tree.rename(at_left, "Remaining").unwrap();
        assert_eq!(texts(&spans, SOURCE), vec!["Left"; 3]);
        // From a use, too, and an argument.
        assert_eq!(tree.rename(at("Left", 2, 0), "Remaining").unwrap(), spans);
        let spans = tree.rename(at("Amount", 1, 2), "Dose").unwrap();
        assert_eq!(texts(&spans, SOURCE), vec!["Amount"; 2]);
        // A change of case is a rename; the same name too.
        assert_eq!(tree.rename(at_left, "LEFT").unwrap().len(), 3);
        assert_eq!(tree.rename(at_left, "Left").unwrap().len(), 3);
        // A name unused where the local is visible is free.
        assert!(tree.rename(at_left, "Elsewhere").is_ok());
    }

    #[test]
    fn renames_that_would_change_what_the_code_means_are_refused() {
        let tree = tree();
        let at_left = at("Left", 0, 1);
        let refused = |new: &str| tree.rename(at_left, new).unwrap_err();
        // Declared in the scope, in any case.
        assert!(refused("Amount").contains("already declared"));
        assert!(refused("amount").contains("already declared"));
        // Another name the function uses, which the local would shadow.
        assert!(refused("Pain").contains("taken for"), "{}", refused("Pain"));
        // Not names, or words of the language.
        for new in ["", "9Lives", "a b", "Né", "local", "Int", "Self", "default"] {
            assert!(tree.rename(at_left, new).is_err(), "{new}");
        }
        // Names of other kinds aren't renamed yet, nor is nothing.
        let error = tree.prepare_rename(at("Pain", 0, 1)).unwrap_err();
        assert!(error.contains("variable"), "{error}");
        assert!(tree.rename(at("Pain", 0, 1), "Ache").is_err());
        assert!(tree.prepare_rename(at("= Left", 0, 0)).is_err());
        // The text has changed since the tree.
        let mut stale = self::tree();
        stale.edits.push(0..0, 2);
        let error = stale.prepare_rename(at_left + 2).unwrap_err();
        assert!(error.contains("changes"), "{error}");
        // An inherited name the function uses is another name too.
        let source =
            "class Foo extends Actor;\nfunction F()\n{\n    local int L;\n    L = Health;\n}\n";
        let tree = Tree {
            result: Arc::new(usagi_core::parse_program(source).unwrap()),
            text: source.into(),
            problems: Vec::new(),
            edits: Edits::default(),
        };
        let l = source.find("L;").unwrap();
        let error = tree.rename(l, "Health").unwrap_err();
        assert!(error.contains("taken for"), "{error}");
        assert!(tree.rename(l, "Wounds").is_ok());
    }

    #[test]
    fn edits_since_the_tree_move_what_it_finds() {
        let mut tree = tree();
        // Two characters inserted at the start; `Left` renamed in its
        // declaration.
        tree.edits.push(0..0, 2);
        let local = at("Left", 0, 0) + 2;
        tree.edits.push(local..local + 4, 5);
        let now = format!("  {SOURCE}").replacen("Left;", "Right;", 1);
        let declared = now.find("Pain").unwrap();
        let used = now.match_indices("Pain").nth(1).unwrap().0;
        assert_eq!(tree.definition(used), Some(declared..declared + 4));
        // The renamed declaration isn't found, nor what it was.
        assert_eq!(tree.definition(local + 1), None);
        let uses = now.match_indices("Left").next().unwrap().0;
        assert_eq!(tree.definition(uses), None);
        assert_eq!(texts(&tree.references(uses, true), &now), vec!["Left"; 2]);
        // In the inserted text, nothing.
        assert_eq!(tree.hover(1), None);
    }

    #[test]
    fn every_kind_of_symbol() {
        let source = "class Foo extends Actor;
const Max = 3;
enum EHurt { HURT_None };
struct Wound { var int Depth; };
var Wound W;
state Dying
{
Begin:
    Sleep(1);
}
function F(int A) { local int L; }
";
        let result = usagi_core::parse_program(source).unwrap();
        let mut kinds: Vec<_> = result
            .symbols
            .symbols()
            .iter()
            .map(|s| kind(&s.kind))
            .collect();
        kinds.sort();
        kinds.dedup();
        assert_eq!(
            kinds,
            vec![
                "argument",
                "const",
                "enum",
                "enum value",
                "function",
                "label",
                "local",
                "state",
                "struct",
                "struct member",
                "variable"
            ]
        );
    }

    /// Every local and argument of some real files renamed, one at a time:
    /// the renamed text parses and has the same references. Ignored: run with
    /// `USAGI_RENAME_CORPUS=<folder> cargo test --release -p usagi-lsp
    /// rename_corpus -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn rename_corpus() {
        fn files(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    files(&path, found);
                } else if path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("uc"))
                {
                    found.push(path);
                }
            }
        }
        let root = std::env::var("USAGI_RENAME_CORPUS").expect("USAGI_RENAME_CORPUS is set");
        let mut paths = Vec::new();
        files(std::path::Path::new(&root), &mut paths);
        paths.sort();
        let (mut renamed, mut refused) = (0, std::collections::BTreeMap::<String, usize>::new());
        for path in paths.iter().step_by(15) {
            let text = usagi_core::decode(&std::fs::read(path).unwrap());
            let Ok(result) = usagi_core::parse_program(&text) else {
                continue;
            };
            let result = Arc::new(result);
            let tree = Tree {
                result: result.clone(),
                text: text.as_str().into(),
                problems: Vec::new(),
                edits: Edits::default(),
            };
            let symbols = &result.symbols;
            let totals = |s: &usagi_core::symbols::SymbolTable| {
                (
                    s.references().len(),
                    s.unresolved_uses().len(),
                    s.member_uses().len(),
                )
            };
            for (id, symbol) in symbols.iter() {
                if !matches!(
                    symbol.kind,
                    SymbolKind::Local { .. } | SymbolKind::Argument { .. }
                ) {
                    continue;
                }
                let offset = symbol.span.start;
                let spans = match tree.rename(offset, "Zq_Renamed") {
                    Ok(spans) => spans,
                    Err(error) => {
                        *refused.entry(error).or_default() += 1;
                        continue;
                    }
                };
                let mut changed = text.clone();
                let mut ordered = spans.clone();
                ordered.sort_by_key(|s| std::cmp::Reverse(s.start));
                for span in ordered {
                    changed.replace_range(span, "Zq_Renamed");
                }
                let after = usagi_core::parse_program(&changed)
                    .unwrap_or_else(|e| panic!("{}: {e:?}", path.display()));
                assert_eq!(
                    totals(&after.symbols),
                    totals(symbols),
                    "{}",
                    path.display()
                );
                let (new_id, _) = after
                    .symbols
                    .iter()
                    .find(|(_, s)| s.name.as_str() == "Zq_Renamed")
                    .unwrap_or_else(|| panic!("{}: {}", path.display(), symbol.name.as_str()));
                assert_eq!(
                    after.symbols.references_to(new_id).count(),
                    symbols.references_to(id).count(),
                    "{}: {}",
                    path.display(),
                    symbol.name.as_str()
                );
                renamed += 1;
            }
        }
        eprintln!("{renamed} renamed; refused: {refused:#?}");
    }
}
