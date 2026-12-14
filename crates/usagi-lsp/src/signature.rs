//! Signature help: while the cursor is in a call's arguments, the signature
//! of the function called, with the parameter the cursor is at.
//!
//! The call is found with the lexer, so it works while the text doesn't
//! parse, which it never does as a call is typed.

use std::ops::Range;

use lsp_types::{ParameterInformation, ParameterLabel, SignatureHelp, SignatureInformation};
use usagi_core::lexer::{Token, TokenKind, lex};

/// A call the cursor is in the arguments of.
#[derive(Debug, PartialEq, Eq)]
pub struct CallSite {
    /// The name of the function called.
    pub name: Range<usize>,
    /// The argument the cursor is at, from 0: the commas before it, in the
    /// call's own parentheses.
    pub active: usize,
}

/// Words that precede the name of a function being declared, not called.
const DECLARING: &[&str] = &[
    "function",
    "event",
    "delegate",
    "operator",
    "preoperator",
    "postoperator",
    "state",
];

/// The call the cursor, at `offset` in `text`, is in the arguments of: the
/// nearest `(` before it that's still open and follows a name, with only
/// parentheses and brackets of other things between.
pub fn call_at(text: &str, offset: usize) -> Option<CallSite> {
    let tokens = lex(text);
    // A string, a name or a comment the cursor is inside isn't code.
    if tokens.iter().any(|t| {
        t.span.start < offset
            // A comment or a directive to the end of its line goes on until
            // the line break.
            && (offset < t.span.end
                || (offset == t.span.end
                    && matches!(t.kind, TokenKind::LineComment | TokenKind::Directive)))
            && matches!(
                t.kind,
                TokenKind::String
                    | TokenKind::Name
                    | TokenKind::ObjectPath
                    | TokenKind::LineComment
                    | TokenKind::BlockComment
                    | TokenKind::Directive
            )
    }) {
        return None;
    }
    let before: Vec<&Token> = (tokens.iter())
        .filter(|t| t.span.end <= offset)
        .filter(|t| {
            !matches!(
                t.kind,
                TokenKind::Whitespace | TokenKind::LineComment | TokenKind::BlockComment
            )
        })
        .collect();
    let mark = |token: &Token| match token.kind {
        TokenKind::Punctuation => &text[token.span.clone()],
        _ => "",
    };
    let mut depth = 0usize;
    let mut commas = 0usize;
    for i in (0..before.len()).rev() {
        match mark(before[i]) {
            ")" | "]" => depth += 1,
            "[" if depth > 0 => depth -= 1,
            "[" => commas = 0,
            "(" if depth > 0 => depth -= 1,
            "(" => {
                if let Some(name) = callee(text, &before[..i]) {
                    return Some(CallSite {
                        name,
                        active: commas,
                    });
                }
                // Only parentheses: what's inside doesn't count for what's
                // outside.
                commas = 0;
            }
            "," if depth == 0 => commas += 1,
            ";" | "{" | "}" => return None,
            _ => {}
        }
    }
    None
}

/// The name a `(` after `before` is the call of, if it's one: not a
/// declaration's, nor a keyword's (`if (`).
fn callee(text: &str, before: &[&Token]) -> Option<Range<usize>> {
    let name = before.last().filter(|t| t.kind == TokenKind::Identifier)?;
    if let Some(previous) = before.len().checked_sub(2).map(|i| before[i]) {
        let word = &text[previous.span.clone()];
        let declares = match previous.kind {
            // A return type.
            TokenKind::Identifier => true,
            TokenKind::Keyword => DECLARING.iter().any(|d| d.eq_ignore_ascii_case(word)),
            _ => false,
        };
        if declares {
            return None;
        }
    }
    Some(name.span.clone())
}

/// The ranges of the parameters in a function's declaration `label`
/// (`function F(int A, float B)`), which is in the last parentheses of it.
pub fn parameters(label: &str) -> Vec<Range<usize>> {
    let mut depth = 0usize;
    let mut open = None;
    let mut last = None;
    for (i, c) in label.char_indices() {
        match c {
            '(' => {
                if depth == 0 {
                    open = Some(i + 1);
                }
                depth += 1;
            }
            ')' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    last = open.map(|open| open..i);
                }
            }
            _ => {}
        }
    }
    let Some(list) = last else {
        return Vec::new();
    };
    let mut ranges = Vec::new();
    let mut start = list.start;
    let mut depth = 0usize;
    let mut push = |from: usize, to: usize| {
        let text = &label[from..to];
        let lead = text.len() - text.trim_start().len();
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            ranges.push(from + lead..from + lead + trimmed.len());
        }
    };
    for (i, c) in label[list.clone()].char_indices() {
        let at = list.start + i;
        match c {
            '(' | '<' | '[' => depth += 1,
            ')' | '>' | ']' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                push(start, at);
                start = at + 1;
            }
            _ => {}
        }
    }
    push(start, list.end);
    ranges
}

/// A function's declaration, as `declaration_line` gives it, as a label: not
/// the body of one that's all on a line.
pub fn label(declaration: &str) -> String {
    declaration
        .split('{')
        .next()
        .unwrap_or("")
        .trim()
        .to_string()
}

/// The help for `label`, a function's declaration on one line, with the
/// argument `active` of the call.
pub fn help(label: String, active: usize) -> SignatureHelp {
    let parameters: Vec<ParameterInformation> = parameters(&label)
        .into_iter()
        .map(|range| ParameterInformation {
            label: ParameterLabel::LabelOffsets([range.start as u32, range.end as u32]),
            documentation: None,
        })
        .collect();
    let active = u32::try_from(active).unwrap_or(u32::MAX);
    SignatureHelp {
        signatures: vec![SignatureInformation {
            label,
            documentation: None,
            parameters: Some(parameters),
            active_parameter: Some(active),
        }],
        active_signature: Some(0),
        active_parameter: Some(active),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The call at the `|` in `text`, as its name and active argument.
    fn at(text: &str) -> Option<(String, usize)> {
        let offset = text.find('|').unwrap();
        let text = text.replacen('|', "", 1);
        call_at(&text, offset).map(|site| (text[site.name].to_string(), site.active))
    }

    fn some(name: &str, active: usize) -> Option<(String, usize)> {
        Some((name.to_string(), active))
    }

    #[test]
    fn the_call_the_cursor_is_in() {
        assert_eq!(at("F(|"), some("F", 0));
        assert_eq!(at("F(1, |"), some("F", 1));
        assert_eq!(at("F(1, 2|"), some("F", 1));
        assert_eq!(at("F(A, G(1, 2), |)"), some("F", 2));
        assert_eq!(at("F(A, G(1, |"), some("G", 1));
        assert_eq!(at("F(A, (B + 1), |"), some("F", 2));
        assert_eq!(at("F(A, (B, |"), some("F", 1));
        assert_eq!(at("F(A[1, |"), some("F", 0));
        assert_eq!(at("X = Other.F(1, |"), some("F", 1));
        assert_eq!(at("Super(Pawn).F(1,\n  |"), some("F", 1));
        assert_eq!(at("F\n(|"), some("F", 0));
    }

    #[test]
    fn where_there_is_no_call() {
        assert_eq!(at("F(1)|"), None);
        assert_eq!(at("if (|"), None);
        assert_eq!(at("X = (1 + |"), None);
        assert_eq!(at("F(1); |"), None);
        assert_eq!(at("F(\"a, |b\")"), None);
        assert_eq!(at("F(1, // x, |\n"), None);
        assert_eq!(at("function F(int A, |"), None);
        assert_eq!(at("function int F(int A, |"), None);
        assert_eq!(at("{ F(|"), some("F", 0));
        assert_eq!(at("F(1) { |"), None);
        assert_eq!(at("|"), None);
    }

    #[test]
    fn a_functions_parameters() {
        let label = "native(1) static function int F(int A, optional class<Actor> B, out int C[4])";
        let found: Vec<_> = parameters(label).into_iter().map(|r| &label[r]).collect();
        assert_eq!(found, ["int A", "optional class<Actor> B", "out int C[4]"]);
        assert!(parameters("function F()").is_empty());
        assert!(parameters("function F").is_empty());
        let one = "function G( int A )";
        assert_eq!(&one[parameters(one)[0].clone()], "int A");
        let help = help(label.into(), 1);
        assert_eq!(help.active_parameter, Some(1));
        let signature = &help.signatures[0];
        assert_eq!(signature.parameters.as_ref().unwrap().len(), 3);
    }
}
