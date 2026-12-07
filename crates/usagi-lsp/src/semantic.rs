//! Highlighting (`textDocument/semanticTokens`): the lexer's tokens, with
//! names told apart by the symbol table of the document's last tree.
//!
//! The lexer never fails, so highlighting works while the text is broken.
//! Names are coloured in one of two ways:
//! - **When the tree is of the current text**, each name by what it declares
//!   or refers to, by its position.
//! - **When the tree is older** (the text has changed since it last parsed),
//!   each name by what the tree declares it as, by name, since positions in
//!   the tree no longer fit the text. A name the tree uses for two kinds of
//!   things (a local and a property, say) isn't coloured.
//!
//! The editor asks for tokens right after each change, before the pause and
//! the parse, so without the second way names would lose their colours on
//! every key.

use std::collections::HashMap;

use lsp_types::{SemanticToken, SemanticTokenModifier, SemanticTokenType, SemanticTokensLegend};
use usagi_core::ast::VarModifier;
use usagi_core::lexer::{Token, TokenKind, lex};
use usagi_core::{ProgramResult, ReferenceKind, SymbolKind};

use crate::document::Document;

/// What a token is, as the legend lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Kind {
    Keyword,
    Comment,
    String,
    Number,
    Macro,
    Type,
    Struct,
    Enum,
    EnumMember,
    Function,
    Property,
    Variable,
    Parameter,
    Label,
    Namespace,
}

const TYPES: [SemanticTokenType; 15] = [
    SemanticTokenType::KEYWORD,
    SemanticTokenType::COMMENT,
    SemanticTokenType::STRING,
    SemanticTokenType::NUMBER,
    SemanticTokenType::MACRO,
    SemanticTokenType::TYPE,
    SemanticTokenType::STRUCT,
    SemanticTokenType::ENUM,
    SemanticTokenType::ENUM_MEMBER,
    SemanticTokenType::FUNCTION,
    SemanticTokenType::PROPERTY,
    SemanticTokenType::VARIABLE,
    SemanticTokenType::PARAMETER,
    SemanticTokenType::new("label"),
    SemanticTokenType::NAMESPACE,
];

/// Modifiers, as bits in the order of the legend's.
const DECLARATION: u32 = 1 << 0;
const READONLY: u32 = 1 << 1;
const DEFAULT_LIBRARY: u32 = 1 << 2;

pub fn legend() -> SemanticTokensLegend {
    SemanticTokensLegend {
        token_types: TYPES.to_vec(),
        token_modifiers: vec![
            SemanticTokenModifier::DECLARATION,
            SemanticTokenModifier::READONLY,
            SemanticTokenModifier::DEFAULT_LIBRARY,
        ],
    }
}

/// The types the compiler itself declares, which no class does (UCC's
/// `FScriptCompiler::GetVarType`, `Editor/Src/UnScrCom.cpp`).
const BUILT_IN_TYPES: &[&str] = &["bool", "byte", "float", "int", "name", "pointer", "string"];

/// A class and modifiers for a name.
pub(crate) type Class = (Kind, u32);

/// What the names of a document are, from its last tree.
#[derive(Default)]
pub struct Names {
    /// The version of the text the tree is of.
    pub version: i32,
    /// By the byte offset where each name starts, in that version.
    by_offset: HashMap<usize, Class>,
    /// By name, in lowercase: what the tree declares each as, when it
    /// declares it as one kind of thing.
    by_name: HashMap<String, Option<Class>>,
}

impl Names {
    pub fn new(version: i32, tree: &ProgramResult) -> Self {
        let symbols = &tree.symbols;
        let mut names = Names {
            version,
            ..Names::default()
        };
        for symbol in symbols.symbols() {
            let (kind, modifiers) = symbol_class(&symbol.kind);
            names
                .by_offset
                .insert(symbol.span.start, (kind, modifiers | DECLARATION));
            let entry = names.by_name.entry(symbol.name.to_lowercase());
            let class = Some((kind, modifiers));
            entry
                .and_modify(|known| {
                    if *known != class {
                        *known = None;
                    }
                })
                .or_insert(class);
        }
        for reference in symbols.references() {
            let symbol = symbols.symbol(reference.symbol);
            names
                .by_offset
                .insert(reference.span.start, symbol_class(&symbol.kind));
        }
        // Names declared in other classes, which are only ever called, read
        // or written: what's called is a function, and the rest a variable.
        let uses = (symbols.unresolved_uses().iter())
            .map(|u| (u.span.start, u.kind))
            .chain(symbols.member_uses().iter().map(|u| (u.span.start, u.kind)));
        for (start, kind) in uses {
            let class = match kind {
                ReferenceKind::Call => (Kind::Function, 0),
                _ => (Kind::Property, 0),
            };
            names.by_offset.entry(start).or_insert(class);
        }
        names
    }

    /// What the lookups found the names declared in other classes are, by
    /// where each starts, for the version of the text the names are of.
    pub fn classified(&mut self, classes: &[(usize, Class)]) {
        self.by_offset.extend(classes.iter().copied());
    }

    fn class(&self, current: bool, start: usize, text: &str) -> Option<Class> {
        if current {
            self.by_offset.get(&start).copied()
        } else {
            self.by_name.get(&text.to_lowercase()).copied().flatten()
        }
    }
}

/// How a name is coloured by what it declares: a `const` and a `var const`
/// are read-only, which themes colour as constants, as enum values are.
pub(crate) fn symbol_class(kind: &SymbolKind) -> Class {
    match kind {
        SymbolKind::Const { .. } => (Kind::Variable, READONLY),
        SymbolKind::Variable { modifiers, .. } if modifiers.contains(&VarModifier::Const) => {
            (Kind::Property, READONLY)
        }
        SymbolKind::Variable { .. } | SymbolKind::StructMember { .. } => (Kind::Property, 0),
        SymbolKind::Argument { .. } => (Kind::Parameter, 0),
        SymbolKind::Local { .. } => (Kind::Variable, 0),
        SymbolKind::Enum => (Kind::Enum, 0),
        SymbolKind::EnumValue { .. } => (Kind::EnumMember, 0),
        SymbolKind::Struct => (Kind::Struct, 0),
        SymbolKind::Function { .. } => (Kind::Function, 0),
        SymbolKind::State { .. } => (Kind::Namespace, 0),
        SymbolKind::Label => (Kind::Label, 0),
    }
}

/// The document's tokens, encoded as the protocol wants them: each relative
/// to the one before, with columns and lengths in UTF-16 code units, and a
/// token over several lines split into one per line.
pub fn tokens(document: &Document, names: Option<&Names>) -> Vec<SemanticToken> {
    let text = &document.text;
    let current = names.is_some_and(|n| n.version == document.version);
    let lexed = lex(text);
    // Where the default properties start: past it, nothing is declared.
    let defaults = (lexed.iter())
        .position(|t| text[t.span.clone()].eq_ignore_ascii_case("defaultproperties"))
        .unwrap_or(lexed.len());
    let mut encoded = Vec::new();
    let (mut line, mut column) = (0, 0);
    for (i, token) in lexed.iter().enumerate() {
        let Some((kind, modifiers)) = classify(text, &lexed, i, names, current, i < defaults)
        else {
            continue;
        };
        let mut start = token.span.start;
        for piece in text[token.span.clone()].split_inclusive('\n') {
            let piece = piece.trim_end_matches(['\r', '\n']);
            if !piece.is_empty() {
                let position = document.position(start);
                let delta_line = position.line - line;
                let delta_start = if delta_line == 0 {
                    position.character - column
                } else {
                    position.character
                };
                encoded.push(SemanticToken {
                    delta_line,
                    delta_start,
                    length: piece.encode_utf16().count() as u32,
                    token_type: kind as u32,
                    token_modifiers_bitset: modifiers,
                });
                (line, column) = (position.line, position.character);
            }
            start += text[start..]
                .split_inclusive('\n')
                .next()
                .map_or(0, str::len);
        }
    }
    encoded
}

/// The index of the next token after `i` that isn't whitespace or a
/// comment, the other way if `back`.
fn significant(tokens: &[Token], i: usize, back: bool) -> Option<usize> {
    let skip = |&j: &usize| {
        !matches!(
            tokens[j].kind,
            TokenKind::Whitespace | TokenKind::LineComment | TokenKind::BlockComment
        )
    };
    if back {
        (0..i).rev().find(skip)
    } else {
        (i + 1..tokens.len()).find(skip)
    }
}

/// Whether the identifier at `i` names a type, by where it is: before the
/// name it declares (`var Actor A`, `local Pawn P`, `function Actor F(Pawn
/// Other)`), after `class`, `extends`, `expands` or `within`, or in `class<...>` or
/// `array<...>`. Two names in a row are a type and what it declares, in
/// every declaration UnrealScript has. A struct or enum may be named with
/// its class (`DarkestHourGame.ArtilleryResponse R`).
fn is_type_position(text: &str, tokens: &[Token], i: usize) -> bool {
    let word = |j: usize| &text[tokens[j].span.clone()];
    let one_of = |j: usize, words: &[&str]| words.iter().any(|w| w.eq_ignore_ascii_case(word(j)));
    match significant(tokens, i, false) {
        Some(j) if tokens[j].kind == TokenKind::Identifier => return true,
        // `Class.Struct Name`: the class a struct or enum is declared in.
        Some(j) if word(j) == "." => {
            let qualified = significant(tokens, j, false)
                .filter(|&k| tokens[k].kind == TokenKind::Identifier)
                .and_then(|k| significant(tokens, k, false))
                .is_some_and(|k| tokens[k].kind == TokenKind::Identifier);
            if qualified {
                return true;
            }
        }
        _ => {}
    }
    match significant(tokens, i, true) {
        Some(j) if tokens[j].kind == TokenKind::Keyword => {
            // `class Foo`: the class's own name.
            one_of(j, &["class", "extends", "expands", "within"])
        }
        Some(j) if word(j) == "<" => {
            significant(tokens, j, true).is_some_and(|k| one_of(k, &["class", "array"]))
        }
        _ => false,
    }
}

fn classify(
    text: &str,
    tokens: &[Token],
    i: usize,
    names: Option<&Names>,
    current: bool,
    declarations: bool,
) -> Option<Class> {
    let token = &tokens[i];
    let word = &text[token.span.clone()];
    let class = match token.kind {
        TokenKind::Keyword => (Kind::Keyword, 0),
        TokenKind::LineComment | TokenKind::BlockComment => (Kind::Comment, 0),
        TokenKind::String | TokenKind::Name | TokenKind::ObjectPath => (Kind::String, 0),
        TokenKind::Number => (Kind::Number, 0),
        TokenKind::Directive => (Kind::Macro, 0),
        TokenKind::Identifier => {
            if word.eq_ignore_ascii_case("self") {
                (Kind::Keyword, 0)
            } else if tokens
                .get(i + 1)
                .is_some_and(|next| next.kind == TokenKind::ObjectPath)
                || (declarations && is_type_position(text, tokens, i))
            {
                // `Texture'...'` (the object's class), or a type's name.
                let built_in = BUILT_IN_TYPES.iter().any(|t| t.eq_ignore_ascii_case(word));
                (Kind::Type, if built_in { DEFAULT_LIBRARY } else { 0 })
            } else if let Some(class) = names.and_then(|n| n.class(current, token.span.start, word))
            {
                class
            } else if declarations && BUILT_IN_TYPES.iter().any(|t| t.eq_ignore_ascii_case(word)) {
                (Kind::Type, DEFAULT_LIBRARY)
            } else {
                return None;
            }
        }
        TokenKind::Whitespace | TokenKind::Punctuation | TokenKind::Unknown => return None,
    };
    Some(class)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tokens of `text` as (line, column, text, kind, modifiers), decoded.
    fn decoded(
        text: &str,
        names: Option<&Names>,
        version: i32,
    ) -> Vec<(u32, u32, String, Kind, u32)> {
        let document = Document::new(text.to_string(), version);
        let lines: Vec<&str> = text.split('\n').collect();
        let (mut line, mut column) = (0, 0);
        tokens(&document, names)
            .into_iter()
            .map(|t| {
                line += t.delta_line;
                column = if t.delta_line == 0 {
                    column + t.delta_start
                } else {
                    t.delta_start
                };
                let units: Vec<u16> = lines[line as usize].encode_utf16().collect();
                let slice =
                    String::from_utf16(&units[column as usize..(column + t.length) as usize])
                        .unwrap();
                (
                    line,
                    column,
                    slice,
                    KINDS[t.token_type as usize],
                    t.token_modifiers_bitset,
                )
            })
            .collect()
    }

    const KINDS: [Kind; 15] = [
        Kind::Keyword,
        Kind::Comment,
        Kind::String,
        Kind::Number,
        Kind::Macro,
        Kind::Type,
        Kind::Struct,
        Kind::Enum,
        Kind::EnumMember,
        Kind::Function,
        Kind::Property,
        Kind::Variable,
        Kind::Parameter,
        Kind::Label,
        Kind::Namespace,
    ];

    #[test]
    fn the_legend_lists_every_kind_in_order() {
        assert_eq!(legend().token_types.len(), KINDS.len());
        for (i, kind) in KINDS.iter().enumerate() {
            assert_eq!(*kind as usize, i);
        }
    }

    #[test]
    fn without_a_tree_only_the_lexer_colours() {
        let text = "class Foo extends Actor; // é\n#exec X\nvar int N; /* a\r\n b */ var string S;\nX = Texture'P.T'; Y = 'N'; Z = 1.5 + Self.A;\n";
        let got = decoded(text, None, 1);
        let expected = [
            (0, 0, "class", Kind::Keyword, 0),
            (0, 6, "Foo", Kind::Type, 0),
            (0, 10, "extends", Kind::Keyword, 0),
            (0, 18, "Actor", Kind::Type, 0),
            (0, 25, "// é", Kind::Comment, 0),
            (1, 0, "#exec X", Kind::Macro, 0),
            (2, 0, "var", Kind::Keyword, 0),
            (2, 4, "int", Kind::Type, DEFAULT_LIBRARY),
            (2, 11, "/* a", Kind::Comment, 0),
            (3, 0, " b */", Kind::Comment, 0),
            (3, 6, "var", Kind::Keyword, 0),
            (3, 10, "string", Kind::Type, DEFAULT_LIBRARY),
            (4, 4, "Texture", Kind::Type, 0),
            (4, 11, "'P.T'", Kind::String, 0),
            (4, 22, "'N'", Kind::String, 0),
            (4, 31, "1.5", Kind::Number, 0),
            (4, 37, "Self", Kind::Keyword, 0),
        ];
        let got: Vec<_> = got
            .iter()
            .map(|(l, c, s, k, m)| (*l, *c, s.as_str(), *k, *m))
            .collect();
        assert_eq!(got, expected);
    }

    const SOURCE: &str = "class Foo extends Actor;\nvar int Health;\nfunction F(int Amount)\n{\n    local int N;\n    N = Amount;\n    Health = N;\n    Destroy();\n    Other.Bar = 1;\n}\n";

    fn names() -> Names {
        Names::new(1, &usagi_core::parse_program(SOURCE).unwrap())
    }

    fn named(got: &[(u32, u32, String, Kind, u32)]) -> Vec<(&str, Kind, u32)> {
        (got.iter())
            .filter(|(_, _, _, k, _)| !matches!(k, Kind::Keyword | Kind::Type | Kind::Number))
            .map(|(_, _, s, k, m)| (s.as_str(), *k, *m))
            .collect()
    }

    #[test]
    fn a_current_tree_colours_names_by_what_they_refer_to() {
        let got = decoded(SOURCE, Some(&names()), 1);
        assert_eq!(
            named(&got),
            vec![
                ("Health", Kind::Property, DECLARATION),
                ("F", Kind::Function, DECLARATION),
                ("Amount", Kind::Parameter, DECLARATION),
                ("N", Kind::Variable, DECLARATION),
                ("N", Kind::Variable, 0),
                ("Amount", Kind::Parameter, 0),
                ("Health", Kind::Property, 0),
                ("N", Kind::Variable, 0),
                ("Destroy", Kind::Function, 0),
                ("Other", Kind::Property, 0),
                ("Bar", Kind::Property, 0),
            ]
        );
    }

    #[test]
    fn an_older_tree_colours_names_by_name() {
        // A line added at the top moves every name.
        let text = format!("// new\n{SOURCE}    Health = Amount;\n");
        let got = decoded(&text, Some(&names()), 2);
        let found: Vec<_> = named(&got)
            .into_iter()
            .filter(|(_, k, _)| *k != Kind::Comment)
            .collect();
        assert_eq!(
            found,
            vec![
                ("Health", Kind::Property, 0),
                ("F", Kind::Function, 0),
                ("Amount", Kind::Parameter, 0),
                ("N", Kind::Variable, 0),
                ("N", Kind::Variable, 0),
                ("Amount", Kind::Parameter, 0),
                ("Health", Kind::Property, 0),
                ("N", Kind::Variable, 0),
                ("Health", Kind::Property, 0),
                ("Amount", Kind::Parameter, 0),
            ]
        );
    }

    #[test]
    fn a_name_declared_as_two_kinds_of_thing_isnt_coloured_by_name() {
        let source = "class Foo extends Actor;\nvar int A;\nconst B = 1;\nfunction F() { local int A; A = B; }\n";
        let names = Names::new(1, &usagi_core::parse_program(source).unwrap());
        let got = decoded(&format!("\n{source}"), Some(&names), 2);
        let found: Vec<_> = named(&got).into_iter().map(|(s, k, _)| (s, k)).collect();
        assert_eq!(
            found,
            vec![
                ("B", Kind::Variable),
                ("F", Kind::Function),
                ("B", Kind::Variable)
            ]
        );
    }

    #[test]
    fn every_kind_of_declaration() {
        let source = "class Foo extends Actor;\nenum E { V };\nstruct S { var int M; };\n/* a\n\n b */\nstate T extends Missing\n{\nBegin:\n    goto 'Begin';\n}\n";
        let names = Names::new(1, &usagi_core::parse_program(source).unwrap());
        let got = decoded(source, Some(&names), 1);
        let found: Vec<_> = named(&got).into_iter().map(|(s, k, _)| (s, k)).collect();
        assert_eq!(
            found,
            vec![
                ("E", Kind::Enum),
                ("V", Kind::EnumMember),
                ("S", Kind::Struct),
                ("M", Kind::Property),
                ("/* a", Kind::Comment),
                (" b */", Kind::Comment),
                ("T", Kind::Namespace),
                ("Begin", Kind::Label),
                ("'Begin'", Kind::String),
            ]
        );
    }

    #[test]
    fn type_names_by_where_they_are() {
        let text = "Pawn
class Foo extends Actor within Controller;
var() config Pawn P, Q;
var class<Weapon> W;
var array< /* x */ Gun> Guns;
function Actor F(Pawn Other, int N)
{
    local Inventory I;
    local Game.Result R;
    Spawn(class'Gun');
    N = int(string(N));
}
defaultproperties
{
    Begin Object Class=Gun Name=G
    End Object
}
";
        let types: Vec<_> = decoded(text, None, 1)
            .into_iter()
            .filter(|(_, _, _, k, _)| *k == Kind::Type)
            .map(|(_, _, s, _, m)| (s, m))
            .collect();
        let expected = [
            ("Foo", 0),
            ("Actor", 0),
            ("Controller", 0),
            ("Pawn", 0),
            ("Weapon", 0),
            ("Gun", 0),
            ("Actor", 0),
            ("Pawn", 0),
            ("int", DEFAULT_LIBRARY),
            ("Inventory", 0),
            ("Game", 0),
            ("Result", 0),
            ("int", DEFAULT_LIBRARY),
            ("string", DEFAULT_LIBRARY),
        ];
        let expected: Vec<_> = expected.iter().map(|(s, m)| (s.to_string(), *m)).collect();
        assert_eq!(types, expected);
    }

    #[test]
    fn constant_variables_are_read_only() {
        let kinds = |text: &str| {
            let tree = usagi_core::parse_program(text).unwrap();
            let symbol = &tree.symbols.symbols()[0];
            symbol_class(&symbol.kind)
        };
        assert_eq!(
            kinds("class A;\nvar const int X;\n"),
            (Kind::Property, READONLY)
        );
        assert_eq!(kinds("class A;\nvar int X;\n"), (Kind::Property, 0));
    }

    #[test]
    fn names_classified_by_the_lookups() {
        let text = "class A extends B;\nfunction F() { X = Y; }\n";
        let tree = usagi_core::parse_program(text).unwrap();
        let mut names = Names::new(1, &tree);
        let y = text.find("Y;").unwrap();
        names.classified(&[(y, (Kind::EnumMember, 0))]);
        let found: Vec<_> = decoded(text, Some(&names), 1)
            .into_iter()
            .filter(|(_, _, s, _, _)| s == "X" || s == "Y")
            .map(|(_, _, s, k, _)| (s, k))
            .collect();
        assert_eq!(
            found,
            vec![
                ("X".to_string(), Kind::Property),
                ("Y".to_string(), Kind::EnumMember)
            ]
        );
    }
}
