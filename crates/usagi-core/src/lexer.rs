//! A lexer that never fails: it splits any text into tokens that cover it
//! exactly, in order, whatever the parser would make of it. Editors use it
//! for highlighting, which has to work while the text is broken (see
//! `docs/LANGUAGE_SERVER.md`).
//!
//! It reads literals and comments as [`crate::source::comment_ranges`] does
//! (and as the grammar does where they agree): a string or name ends at its
//! closing quote or at the end of its line, and block comments nest.

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TokenKind {
    /// Spaces, tabs and line breaks.
    Whitespace,
    /// `// ...`, up to the end of the line.
    LineComment,
    /// `/* ... */`, which nests. One that isn't closed runs to the end of the
    /// text.
    BlockComment,
    /// `#exec ...` and the like, up to the end of the line or a `//` comment.
    Directive,
    Identifier,
    /// A word the grammar gives a meaning to (see [`is_keyword`]). Most are
    /// keywords only where the grammar expects them, so a tree can tell that
    /// one is used as a name.
    Keyword,
    /// An integer or float: `12`, `0x1F`, `1.5`, `.5`, `1e-3`, `2.0f`.
    Number,
    /// `"..."`, with `\` escaping the next character.
    String,
    /// `'...'` on its own: a name.
    Name,
    /// `'...'` after a class: the path of an object (`Texture'Pkg.Tex'`,
    /// `class'Actor'`). The class is the identifier or keyword before it.
    ObjectPath,
    /// Any other character the grammar uses (`{`, `;`, `+`, ...).
    Punctuation,
    /// A character the grammar has no use for.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    /// The byte range of the token in the text.
    pub span: Range<usize>,
}

/// The words the grammar matches, in any case, as keywords or modifiers. A
/// test checks this list against the grammar.
const KEYWORDS: &[&str] = &[
    "abstract",
    "array",
    "arraycount",
    "auto",
    "automated",
    "break",
    "cache",
    "cacheexempt",
    "case",
    "class",
    "coerce",
    "collapsecategories",
    "config",
    "const",
    "continue",
    "cppstruct",
    "cpptext",
    "default",
    "defaultproperties",
    "delegate",
    "dependson",
    "deprecated",
    "do",
    "dontcollapsecategories",
    "edfindable",
    "editconst",
    "editconstarray",
    "editinline",
    "editinlinenew",
    "editinlinenotify",
    "editinlineuse",
    "else",
    "enum",
    "event",
    "exec",
    "export",
    "exportstructs",
    "extends",
    "false",
    "final",
    "for",
    "foreach",
    "function",
    "global",
    "globalconfig",
    "goto",
    "guid",
    "hidecategories",
    "hidedropdown",
    "if",
    "ignores",
    "init",
    "input",
    "instanced",
    "intrinsic",
    "iterator",
    "latent",
    "local",
    "localized",
    "long",
    "native",
    "nativereplication",
    "new",
    "noexport",
    "none",
    "noteditinlinenew",
    "notplaceable",
    "operator",
    "optional",
    "out",
    "parseconfig",
    "perobjectconfig",
    "placeable",
    "postoperator",
    "preoperator",
    "private",
    "protected",
    "public",
    "reliable",
    "replication",
    "return",
    "rot",
    "safereplace",
    "showcategories",
    "simulated",
    "singular",
    "skip",
    "state",
    "static",
    "struct",
    "super",
    "switch",
    "transient",
    "travel",
    "true",
    "unreliable",
    "until",
    "var",
    "vect",
    "while",
    "within",
];

/// Whether the grammar gives `word` a meaning, in any case.
pub fn is_keyword(word: &str) -> bool {
    KEYWORDS
        .binary_search_by(|keyword| {
            let keyword = keyword.bytes();
            let word = word.bytes().map(|b| b.to_ascii_lowercase());
            keyword.cmp(word)
        })
        .is_ok()
}

/// The tokens of `text`, in order. Together they cover it exactly.
pub fn lex(text: &str) -> Vec<Token> {
    let bytes = text.as_bytes();
    let mut tokens: Vec<Token> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        let kind = match bytes[i] {
            b' ' | b'\t' | b'\r' | b'\n' => {
                i = skip_while(bytes, i, |b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'));
                TokenKind::Whitespace
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                i = line_end(bytes, i);
                TokenKind::LineComment
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i = block_comment_end(bytes, i);
                TokenKind::BlockComment
            }
            b'#' => {
                let end = line_end(bytes, i);
                i = (bytes[i..end].windows(2))
                    .position(|w| w == b"//")
                    .map_or(end, |n| i + n);
                TokenKind::Directive
            }
            b'"' => {
                i = quoted_end(bytes, i, b'"');
                TokenKind::String
            }
            b'\'' => {
                i = quoted_end(bytes, i, b'\'');
                if follows_class(text, &tokens) {
                    TokenKind::ObjectPath
                } else {
                    TokenKind::Name
                }
            }
            b if b.is_ascii_alphabetic() || b == b'_' => {
                i = skip_while(bytes, i, |b| b.is_ascii_alphanumeric() || b == b'_');
                if is_keyword(&text[start..i]) {
                    TokenKind::Keyword
                } else {
                    TokenKind::Identifier
                }
            }
            b if b.is_ascii_digit() => {
                i = number_end(bytes, i);
                TokenKind::Number
            }
            b'.' if bytes.get(i + 1).is_some_and(u8::is_ascii_digit) => {
                i = number_end(bytes, i);
                TokenKind::Number
            }
            b if b.is_ascii() => {
                i += 1;
                if b.is_ascii_graphic() {
                    TokenKind::Punctuation
                } else {
                    TokenKind::Unknown
                }
            }
            _ => {
                let c = text[i..].chars().next().expect("not at the end");
                i += c.len_utf8();
                TokenKind::Unknown
            }
        };
        tokens.push(Token {
            kind,
            span: start..i,
        });
    }
    tokens
}

/// Whether a quote at the end of `tokens` starts an object's path: it comes
/// after an identifier, or `class`, with nothing but spaces between, as the
/// grammar's `object_literal` reads it. After any other keyword (`case 'A'`,
/// `return 'A'`) it's a name.
fn follows_class(text: &str, tokens: &[Token]) -> bool {
    let mut previous = tokens.iter().rev();
    let mut token = previous.next();
    if token.is_some_and(|t| t.kind == TokenKind::Whitespace) {
        token = previous.next();
    }
    token.is_some_and(|t| match t.kind {
        TokenKind::Identifier => true,
        TokenKind::Keyword => text[t.span.clone()].eq_ignore_ascii_case("class"),
        _ => false,
    })
}

fn skip_while(bytes: &[u8], from: usize, keep: impl Fn(u8) -> bool) -> usize {
    bytes[from..]
        .iter()
        .position(|&b| !keep(b))
        .map_or(bytes.len(), |n| from + n)
}

/// The end of the line `from` is on, before its line break.
fn line_end(bytes: &[u8], from: usize) -> usize {
    let end = skip_while(bytes, from, |b| b != b'\n');
    if end > from && bytes[end - 1] == b'\r' {
        end - 1
    } else {
        end
    }
}

fn block_comment_end(bytes: &[u8], from: usize) -> usize {
    let mut depth = 0;
    let mut i = from;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"/*") {
            depth += 1;
            i += 2;
        } else if bytes[i..].starts_with(b"*/") {
            depth -= 1;
            i += 2;
            if depth == 0 {
                return i;
            }
        } else {
            i += 1;
        }
    }
    bytes.len()
}

/// The end of a string or name starting at `from`: after its closing quote,
/// or at the end of its line if it has none. In a string, `\` escapes the
/// next character (but not a line break).
fn quoted_end(bytes: &[u8], from: usize, quote: u8) -> usize {
    let mut i = from + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' | b'\n' => return i,
            b if b == quote => return i + 1,
            b'\\' if quote == b'"' && !matches!(bytes.get(i + 1), None | Some(b'\r' | b'\n')) => {
                i += 2
            }
            _ => i += 1,
        }
    }
    bytes.len()
}

/// The end of a number starting at `from`: hexadecimal (`0x1F`), or digits
/// with any number of `.`-separated parts (`0.0.5` is accepted by UCC), an
/// exponent and an `f`. A `.` before a name is member access (`A[1].X`), not
/// part of the number.
fn number_end(bytes: &[u8], from: usize) -> usize {
    let digits = |i| skip_while(bytes, i, |b| b.is_ascii_digit());
    if bytes[from] == b'0' && matches!(bytes.get(from + 1), Some(b'x' | b'X')) {
        return skip_while(bytes, from + 2, |b| b.is_ascii_hexdigit());
    }
    let mut i = digits(from);
    let name_follows = |i: usize| {
        bytes
            .get(i)
            .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
    };
    while bytes.get(i) == Some(&b'.') && !name_follows(i + 1) {
        i = digits(i + 1);
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(bytes.get(i + 1), Some(b'+' | b'-')));
        if bytes.get(i + 1 + sign).is_some_and(u8::is_ascii_digit) {
            i = digits(i + 1 + sign);
        }
    }
    if matches!(bytes.get(i), Some(b'f' | b'F')) {
        i += 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;
    use TokenKind::*;

    /// The tokens of `text` other than whitespace, with their text.
    fn tokens(text: &str) -> Vec<(TokenKind, &str)> {
        lex(text)
            .into_iter()
            .filter(|t| t.kind != Whitespace)
            .map(|t| (t.kind, &text[t.span]))
            .collect()
    }

    #[test]
    fn keywords_are_sorted_lowercase_and_match_the_grammar() {
        assert!(KEYWORDS.windows(2).all(|w| w[0] < w[1]));
        assert!(KEYWORDS.iter().all(|k| *k == k.to_lowercase()));
        // Every case-insensitive word the grammar matches, but the suffixes
        // of numbers.
        let grammar = include_str!("UnrealScript.pest");
        let mut words: Vec<&str> = grammar
            .split("^\"")
            .skip(1)
            .filter_map(|rest| rest.split('"').next())
            .filter(|w| w.len() > 1 && w.bytes().all(|b| b.is_ascii_alphabetic()))
            .collect();
        words.sort();
        words.dedup();
        assert_eq!(words, KEYWORDS);
    }

    #[test]
    fn keywords_match_in_any_case() {
        assert!(is_keyword("Function"));
        assert!(is_keyword("DEFAULTPROPERTIES"));
        assert!(!is_keyword("Functions"));
        assert!(!is_keyword(""));
    }

    #[test]
    fn tokens_cover_the_text() {
        let text = "class Foo extends Actor;\r\n\t// é\n#exec X\n\u{1F600}\u{7}";
        let tokens = lex(text);
        let mut end = 0;
        for token in &tokens {
            assert_eq!(token.span.start, end);
            end = token.span.end;
        }
        assert_eq!(end, text.len());
        assert_eq!(
            tokens.iter().map(|t| t.kind).collect::<Vec<_>>(),
            vec![
                Keyword,
                Whitespace,
                Identifier,
                Whitespace,
                Keyword,
                Whitespace,
                Identifier,
                Punctuation,
                Whitespace,
                LineComment,
                Whitespace,
                Directive,
                Whitespace,
                Unknown,
                Unknown,
            ]
        );
        assert!(lex("").is_empty());
    }

    #[test]
    fn comments() {
        assert_eq!(
            tokens("a // b /* c\r\nd"),
            vec![
                (Identifier, "a"),
                (LineComment, "// b /* c"),
                (Identifier, "d")
            ]
        );
        assert_eq!(
            tokens("/* a /* b */ c */ d"),
            vec![(BlockComment, "/* a /* b */ c */"), (Identifier, "d")]
        );
        assert_eq!(tokens("/* a /* b */"), vec![(BlockComment, "/* a /* b */")]);
        assert_eq!(tokens("//"), vec![(LineComment, "//")]);
        assert_eq!(tokens("#exec a\r\n"), vec![(Directive, "#exec a")]);
        assert_eq!(
            tokens("#exec a // b"),
            vec![(Directive, "#exec a "), (LineComment, "// b")]
        );
    }

    #[test]
    fn strings_and_names_end_at_their_quote_or_line() {
        assert_eq!(
            tokens(r#""a\"b // c" d"#),
            vec![(String, r#""a\"b // c""#), (Identifier, "d")]
        );
        assert_eq!(
            tokens("\"a\nb\" c"),
            vec![(String, "\"a"), (Identifier, "b"), (String, "\" c")]
        );
        assert_eq!(tokens("\"a\\\r\n"), vec![(String, "\"a\\")]);
        assert_eq!(tokens("\"a\\"), vec![(String, "\"a\\")]);
        assert_eq!(tokens("'a\\'b"), vec![(Name, "'a\\'"), (Identifier, "b")]);
        assert_eq!(tokens("'a"), vec![(Name, "'a")]);
    }

    #[test]
    fn a_quote_after_a_class_is_an_objects_path() {
        assert_eq!(
            tokens("Texture'Pkg.Group.Tex' class 'Actor'"),
            vec![
                (Identifier, "Texture"),
                (ObjectPath, "'Pkg.Group.Tex'"),
                (Keyword, "class"),
                (ObjectPath, "'Actor'"),
            ]
        );
        assert_eq!(
            tokens("case 'A': X = 'B'; Y('C')"),
            vec![
                (Keyword, "case"),
                (Name, "'A'"),
                (Punctuation, ":"),
                (Identifier, "X"),
                (Punctuation, "="),
                (Name, "'B'"),
                (Punctuation, ";"),
                (Identifier, "Y"),
                (Punctuation, "("),
                (Name, "'C'"),
                (Punctuation, ")"),
            ]
        );
        // Nothing before it.
        assert_eq!(tokens(" 'A'"), vec![(Name, "'A'")]);
    }

    #[test]
    fn numbers() {
        for number in [
            "12", "0x1F", "0X", "1.5", "1.", ".5", "1e5", "1E-3", "2.5e+2f", "2.0f", "0.0.5",
        ] {
            assert_eq!(tokens(number), vec![(Number, number)], "{number}");
        }
        // An `e` that isn't followed by digits isn't an exponent.
        assert_eq!(
            tokens("1e+x"),
            vec![
                (Number, "1"),
                (Identifier, "e"),
                (Punctuation, "+"),
                (Identifier, "x")
            ]
        );
        // A sign is an operator, and `.` before a name is member access.
        assert_eq!(
            tokens("-1 A[1]._B"),
            vec![
                (Punctuation, "-"),
                (Number, "1"),
                (Identifier, "A"),
                (Punctuation, "["),
                (Number, "1"),
                (Punctuation, "]"),
                (Punctuation, "."),
                (Identifier, "_B"),
            ]
        );
    }
}
