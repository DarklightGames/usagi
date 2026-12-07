//! Hover, go-to-definition and references within a document, from its last
//! tree's symbol table.
//!
//! The tree may be older than the text: it's the last one that parsed. An
//! offset in the text as it is now is moved back through the edits since
//! (`Edits::backward`) to look it up, and the spans found are moved forward
//! again. A name an edit has touched since is left out, as its meaning may
//! have changed.

use std::ops::Range;

use usagi_core::ProgramResult;
use usagi_core::ast::AstSpan;
use usagi_core::symbols::{SymbolId, SymbolKind};

use crate::edits::Edits;

/// A document's last tree, the text it was parsed from, its problems, and
/// the edits made to the document since.
pub struct Tree {
    pub result: ProgramResult,
    pub text: String,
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
        let text = &self.text;
        let start = text[..symbol.span.start].rfind('\n').map_or(0, |i| i + 1);
        let end = text[symbol.span.start..]
            .find('\n')
            .map_or(text.len(), |i| symbol.span.start + i);
        let line = text[start..end].trim().trim_end_matches('{').trim_end();
        let mut markdown = format!("```unrealscript\n{line}\n```\n*{}*", kind(&symbol.kind));
        let comment = self.comment_above(start);
        if !comment.is_empty() {
            markdown.push_str("\n\n---\n\n");
            markdown.push_str(&comment);
        }
        Some((markdown, self.edits.forward_span(name)?))
    }

    /// The text of the comments just above the line starting at `start`,
    /// with only whitespace between them and it.
    fn comment_above(&self, start: usize) -> String {
        let mut end = start;
        let mut found: Vec<&str> = Vec::new();
        for comment in self.result.comments.iter().rev() {
            if comment.end > end || !self.text[comment.end..end].trim().is_empty() {
                if comment.end <= end {
                    break;
                }
                continue;
            }
            found.push(&self.text[comment.clone()]);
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
        let lines: Vec<&str> = lines.collect();
        lines.join("\n").trim().to_string()
    }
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

// How hurt it is.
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
            result: usagi_core::parse_program(SOURCE).unwrap(),
            text: SOURCE.to_string(),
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
