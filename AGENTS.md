# AGENTS.md

Guidance for AI coding agents working on this repository. This file covers
the whole workspace; each crate has its own `AGENTS.md` with a map of its
files and the rules that apply only there. Read a crate's file before
working in it.

## Project

usagi is a Cargo workspace of tools for Unreal Engine 2 UnrealScript: it
parses and lints source, compiles it, builds mods with UCC, and reads and
writes package files.

| Crate | What it is | Depends on |
|---|---|---|
| `usagi-pkg` | Reading and writing package files. | — |
| `usagi-runtime` | Classes, objects, values and defaults on top of the package reader; `.int` and `.ini` files; a game's folders. | `pkg` |
| `usagi-core` | The parser, AST, symbol table, lints and formatter. | `pkg`, `runtime` |
| `usagi-io` | Exporting package data to common file formats (and importing textures). | `pkg`, `runtime` |
| `usagi-compiler` | The UnrealScript compiler, ported from UCC. | `pkg`, `runtime`, `core`, `io` |
| `usagi-config` | `usagi.toml` configuration, shared by the CLI and the language server. | `pkg`, `runtime`, `core` |
| `usagi-lsp` | The language server, run by `usagi lsp`. | `pkg`, `runtime`, `core`, `io`, `config` |
| `usagi-cli` | The `usagi` binary. | all of the above |
| `usagi-tui` | A terminal UI for browsing a game's packages and classes; not published. | `pkg`, `runtime`, `io` |
| `usagi-merge` | Merging two versions of a package object by object, as a git mergetool, with a terminal UI; not published. | `pkg`, `runtime` |
| `editors/vscode` | A VS Code extension that runs `usagi lsp`. | — |

The engine's source (UT2004 build 3369) *may* be checked out next to this
repository, at `../UT2k4_v3369`, and is read-only. The documents cite it by
path within it (`Core/Src/UnLinker.cpp`). Read it to check what the engine
does, and take flag values (`CPF_`, `CLASS_`, `RF_`, `PKG_`) from its headers
(`Core/Inc/UnObjBas.h`) rather than from memory.

## Commands

```sh
cargo build --workspace --all-targets   # should finish with no warnings
cargo test --workspace
cargo fmt
cargo llvm-cov --summary-only [-p <crate>]   # coverage (needs cargo-llvm-cov)
```

## Rules for the whole workspace

**Documents are part of the change.** Each area has a document that states
its rules or design, and the code follows it. Update the document in the
same change as the code:

| When you change | Update |
|---|---|
| The CLI: commands, flags, output, exit codes, settings | `docs/CLI.md` (and add a test to `crates/usagi-cli/tests/cli.rs`) |
| What the parser accepts or recovers from | `docs/PERMISSIVE_PARSING.md` |
| Lints: added, removed, renamed, or what they report | `docs/STATIC_ANALYSIS.md` |
| Formatting rules | `docs/FORMATTING.md` |
| What `usagi-pkg` reads, or where it differs from the doc | `docs/PACKAGE_FORMAT.md` |
| The runtime's API | `docs/RUNTIME.md` |
| How defaults are worked out | `docs/DEFAULTS.md` |
| Exporting and importing assets | `docs/ASSET_PIPELINE.md` |
| The compiler | `docs/COMPILER.md` |
| The language server | `docs/LANGUAGE_SERVER.md` |
| The TUI's panes and keys | `docs/TUI.md` |
| `usagi-merge`: how it merges, its groups, keys, options and plan files | `docs/MERGE.md` |
| A surprising UCC type rule found by a check | `docs/UCC_TYPE_QUIRKS.md` |
| Where usagi's compiler differs from UCC (an extension, different output, stricter) | `docs/UCC_DIFFERENCES.md` |
| The index of uses behind renaming | `docs/RENAME.md` |
| Analysis across classes (the project index) | `docs/PROJECT_ANALYSIS.md` |

Two more documents are for reading rather than keeping in step:
`docs/PACKAGE_REFERENCES.md` explains what happens to references when
something in a package is renamed or deleted, and `docs/WISHLIST.md` lists
ideas not yet built.

**Coverage.** These have 100% line, region and function coverage from their
own tests, and must keep it: `usagi-pkg` (with `--all-features`),
`usagi-runtime`, `usagi-io`, and in `usagi-core` the parser, visitor,
formatter, `defaults.rs` and `project_lint.rs`. Test every new branch. When
a branch can't be reached (the grammar or format rules it out), restructure
the code (an infallible helper, or an `expect` stating the guarantee) rather
than leave it untested.

**Don't hard-code what the packages say.** Take values from the game's
compiled packages through the runtime, not from tables written into usagi:
enum values and names, property names, types, layouts and defaults, class
chains, declared flags, and a game's file format. A game or mod can differ
from the engine's source, and a copied table goes stale without notice.
Hard-code only what the engine itself fixes and the packages can't say (the
file format's constants, flag values from the engine's headers, classes
declared only in C++), and cite the engine source where you do.

**Paths and separators.** CI runs on Windows too, so code and tests must not
depend on `/` or `\`. Build paths with `Path::join`, not string formatting.
When a command echoes a path it was given, expect it exactly as given in a
test (rebuilding it with `join` gives backslashes on Windows). Where a path
must be compared or printed in a fixed form, normalise it explicitly.

**Source encoding.** UnrealScript files are single-byte (Latin-1, as UCC
reads them) or UTF-16, not UTF-8; see `crates/usagi-core/src/source.rs`.

## Real game files

Tests build their packages as bytes; there are no game files in the
repository. Changes are checked against real games and source trees on a
local install, under these rules:

- **Game installs and corpora are read-only.** Never write to them. Anything
  that writes (a build, `--fix`, `pkg dumpint`, R019's fixes) runs on a
  scratch copy.
- **Shipped engine code is never edited.** If it doesn't parse, fix the
  parser.
- **Don't pull from Git LFS** unless explicitly asked: bandwidth is very
  limited. Use the files already checked out; don't run `git lfs
  pull`/`fetch`, check out other revisions of an LFS repository, or run
  `usagi pkg diff --online`.

## Releasing

Releases are built by `.github/workflows/release.yml` when a `v*` tag is
pushed; it publishes the crates to crates.io (`usagi-pkg`, `usagi-runtime`,
`usagi-core`, `usagi-io`, `usagi-compiler`, `usagi-config`, `usagi-lsp`,
then `usagi-cli`), attaches the VS Code extension's `.vsix` and publishes
it to the Visual Studio Marketplace. Before tagging, set to the tag's version:

- `version` in the root `Cargo.toml` (the crates inherit it);
- the `version` of every internal `usagi-*` dependency in the crates'
  `Cargo.toml` files (dev-dependencies, and `usagi-tui` and `usagi-merge`,
  which aren't published, may leave it out);
- `version` in `editors/vscode/package.json`.
