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
use usagi_core::symbols::{SymbolId, SymbolKind};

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
            let id = symbols.symbol_at(offset)?;
            Some((id, span(&symbols.symbol(id).span)))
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
        (declared.into_iter())
            .chain(symbols.references_to(id).map(|r| span(&r.span)))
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
            &self.result.comments,
            symbol.span.start,
            &symbol.kind,
            None,
        );
        Some((markdown, self.edits.forward_span(name)?))
    }

    /// What the name at `offset` may be that the file's table doesn't
    /// resolve (an inherited name, or another object's member), and the
    /// name's span in the text as it is now.
    pub fn target_at(&self, offset: usize) -> Option<(Target, Range<usize>)> {
        let symbols = &self.result.symbols;
        let contains = |s: &AstSpan, offset: usize| s.start <= offset && offset < s.end;
        let at = |offset: usize| {
            let offset = self.edits.backward(offset)?;
            if let Some(used) =
                (symbols.unresolved_uses().iter()).find(|u| contains(&u.span, offset))
            {
                return Some((Target::Use(used.clone()), span(&used.span)));
            }
            let member = (symbols.member_uses().iter()).find(|m| contains(&m.span, offset))?;
            Some((Target::Member(member.clone()), span(&member.span)))
        };
        let (target, name) = at(offset).or_else(|| at(offset.checked_sub(1)?))?;
        Some((target, self.edits.forward_span(name)?))
    }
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
        let start = path.start + text[path.clone()].rfind('.').map_or(0, |dot| dot + 1);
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

/// The line in `text` a declaration starting at `start` is on, as Markdown,
/// with what it is (`kind`) and the comments just above it.
pub fn describe_line(text: &str, comments: &[Range<usize>], start: usize, kind: &str) -> String {
    let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
    let line = declaration_line(text, start);
    let mut markdown = format!("```unrealscript\n{line}\n```\n*{kind}*");
    let comment = comment_above(text, comments, line_start);
    if !comment.is_empty() {
        markdown.push_str("\n\n---\n\n");
        markdown.push_str(&comment);
    }
    markdown
}

/// The line in `text` a declaration starting at `start` is on, trimmed,
/// without the brace that opens its body.
pub fn declaration_line(text: &str, start: usize) -> &str {
    let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
    let end = text[start..].find('\n').map_or(text.len(), |i| start + i);
    text[line_start..end]
        .trim()
        .trim_end_matches('{')
        .trim_end()
}

/// What a symbol declared at `start` is, as Markdown (see [`describe_line`]):
/// in `owner`, if it's another class's.
pub fn describe(
    text: &str,
    comments: &[Range<usize>],
    start: usize,
    symbol: &SymbolKind,
    owner: Option<&str>,
) -> String {
    let what = match owner {
        Some(owner) => format!("{} in {owner}", kind(symbol)),
        None => kind(symbol).to_string(),
    };
    describe_line(text, comments, start, &what)
}

/// The text of the comments just above the line starting at `start`,
/// with only whitespace between them and it.
pub fn comment_above(text: &str, comments: &[Range<usize>], start: usize) -> String {
    let mut end = start;
    let mut found: Vec<&str> = Vec::new();
    for comment in comments.iter().rev() {
        if comment.end > end {
            continue;
        }
        // Only whitespace between it and what's below it, and it starts its
        // own line: not the comment at the end of the line above.
        let line_start = text[..comment.start].rfind('\n').map_or(0, |i| i + 1);
        let own_line = text[line_start..comment.start].trim().is_empty();
        if !text[comment.end..end].trim().is_empty() || !own_line {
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
            markdown.starts_with(
                "```unrealscript\nfunction Hurt(int Amount)\n```\n*argument*\n\n---\n\nHurts it."
            ),
            "{markdown}"
        );
        let (markdown, _) = tree.hover(at("Left =", 0, 0)).unwrap();
        assert_eq!(markdown, "```unrealscript\nlocal int Left;\n```\n*local*");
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
}
