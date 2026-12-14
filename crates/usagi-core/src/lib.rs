pub mod ast;
pub mod defaults;
pub mod fix;
pub mod flow;
pub mod format;
pub mod lexer;
pub mod lint;
pub mod operators;
pub mod parser;
pub mod project;
pub mod project_lint;
pub mod project_refs;
pub mod source;
pub mod suppression;
pub mod symbols;
pub mod type_check;
pub mod typing;
pub mod visitor;

// Re-export main parsing functions and types for library consumers
pub use fix::{Applicability, Edit, Fix};
pub use lint::{Category, FixAvailability, Lint, LintSelection};
pub use operators::Precedences;
pub use parser::{
    ParseMode, ParseOptions, ParsingError, ProgramError, ProgramErrorSeverity, ProgramResult, Rule,
    STACK_SIZE, SourceResult, check_file_name, parse_bytes, parse_bytes_with_precedences,
    parse_expression, parse_program, parse_program_with, parse_program_with_precedences,
    parse_with_rule,
};
pub use project::{ClassId, Declaration, Lookup, Origin, Parent, Problem, Project};
pub use source::{Decoded, LineIndex, SourceEncoding, decode, decode_source, encode};
pub use suppression::Suppressions;
pub use symbols::{
    MemberOf, MemberUse, ObjectReference, Reference, ReferenceKind, Symbol, SymbolKind,
    SymbolTable, UnresolvedName, UnresolvedUse,
};
