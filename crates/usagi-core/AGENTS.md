# usagi-core

The library (`usagi_core`): parser, AST, symbol table, lints and formatter.

| Path | Contents |
|---|---|
| `src/UnrealScript.pest` | The grammar (pest). `defaultproperties` blocks aren't in it: the `t3d` crate (crates.io) parses them. |
| `src/parser.rs` | Builds the AST from the parse tree; `parse_program`/`parse_program_with`. |
| `src/ast.rs` | The AST. |
| `src/source.rs` | Reading source files (Latin-1 or UTF-16). |
| `src/symbols.rs` | The per-file symbol table: declarations, scopes and resolved references. |
| `src/visitor.rs` | The lint checks. |
| `src/lint.rs` | The lint registry (codes, names, categories, severities) and `LintSelection`. |
| `src/fix.rs` | Lint fixes (`Fix`). |
| `src/project.rs` | The project index (`Project`): the classes there are, which extends which, and what each declares, chaining the per-file symbol tables. |
| `src/flow.rs` | A dataflow pass over each function body, run while the symbol table is built. |
| `src/typing.rs` | An expression's type as far as a lint needs it (names, members, calls), looked up through the `Project`. Not a type checker. |
| `src/type_check.rs` | Types for the type-checking lints (C025, S024): a value's type from the symbol table's `Operand`s, and whether it fits a place (`fit`), as UCC's `MatchesType` and `ConversionCost`. Only types known for sure. |
| `src/operators.rs` | `Precedences`: how loosely each binary operator binds, from a class's `usagi_runtime::OperatorTable` or the stock `Object` table; used by `parse_program_with_precedences`. |
| `src/defaults.rs` | Classes' defaults from source: `SourceClasses`, the project as a `usagi_runtime::ClassSource`. |
| `src/project_refs.rs` | The index of uses a rename needs (`uses`, `Subject`, `Uses`). See `docs/RENAME.md`. |
| `src/project_lint.rs` | Lints that look at other classes, run on the indexed project (`lint_in`, with a shared `Context`). |
| `src/suppression.rs` | Suppression comments (`// usagi: ignore[S008]`, `ignore-file[...]`), applied in `parse_program_with`. |
| `src/lexer.rs` | A lexer that never fails (`lex`, `is_keyword`), for highlighting text the parser may reject. |
| `src/format/` | The formatter: `printer.rs` prints in the house style; `normalize.rs` undoes what formatting may change, so `format::equivalent` can check the result is the same program. |
| `tests/` | Mostly one file per module. The ones to know: `parser/` (the grammar, by construct), `programs.rs` (permissive parsing), `lints.rs` (lints), `symbols.rs` (symbol table), `formatter.rs` and `format.rs` (formatter output and safety check), and `lexer.rs` and `project_refs_corpus.rs`, ignored, which run on a corpus. |

## Checking against a corpus

Validate parser and lint changes against a large body of real UnrealScript,
such as a UE2 game's source tree (read-only):

```sh
cargo build --release -p usagi-cli
cd <root>
usagi parse --no-config --format quiet --statistics .   # every file should parse
usagi lint --no-config --format tsv . > lints.tsv       # then diff against a previous run
```

## Parser

UE2 accepts code that a strict reading of UnrealScript rejects, and legacy
code relies on it. Whenever the parser starts accepting or recovering from
something new, add the rule to `docs/PERMISSIVE_PARSING.md` (which explains
how) and a regression test to `tests/programs.rs`.

## Adding a lint

1. Add it to the `lints!` table in `src/lint.rs` with the next free code in
   its category (`C` correctness, `S` suspicious, `P` performance,
   `R` redundancy, `N` naming, `D` documentation), a kebab-case name, a
   severity, whether it has a fix (`Always`, `Sometimes`, `Never`) and a
   one-line summary. Codes are stable: never reuse or renumber one.
2. Report it from `src/visitor.rs` with `visitor.report(...)` or
   `visitor.report_with_fix(...)`. Make the span cover only the offending
   text. Use the symbol table for anything that depends on names; names it
   can't resolve (such as inherited members) are unknown, not errors.
3. Add tests to `tests/lints.rs` for code that should and shouldn't trigger
   it.
4. Run it on the corpus (`usagi lint --select <code>`), read through the hits, and add exemptions
   for false positives, each with a test.
5. Add it to `docs/STATIC_ANALYSIS.md`. The `every_lint_is_documented` test
   fails otherwise.

A safe fix must never change what the code does, or lose or orphan a
comment: use `visitor.deletion(...)` (which offers no fix when a comment is
on the deleted lines) and `visitor.has_comment_in(...)`. Test it with
`assert_fix`, and check it with `usagi lint --diff` and `--fix` on a copy of
the corpus.

When a type-checking lint turns up a surprising UCC rule, add it to
`docs/UCC_TYPE_QUIRKS.md`.

## Formatter

Formatting must never change what the code means: `format_text` checks
every result with `format::equivalent`, so anything the formatter may change
has to be undone by `format/normalize.rs`. Every rule is in
`docs/FORMATTING.md` and has a test in `tests/formatter.rs`. On the corpus,
every file should format, the output should be the same program, and
formatting it again should change nothing.
