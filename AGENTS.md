# AGENTS.md

Guidance for AI coding agents working on this repository.

## Project

usagi is a Cargo workspace for parsing Unreal Engine 2 UnrealScript, running
static analysis on it, building mods with UCC, and reading package files:

| Crate | Contents |
|---|---|
| `crates/usagi-core` | The library (`usagi_core`): parser, AST, symbol table and lints. |
| `crates/usagi-pkg` | The package reader (`usagi_pkg`). See [Packages](#packages). |
| `crates/usagi-runtime` | Classes and objects on top of the package reader (`usagi_runtime`): layouts, values, classes' defaults worked out through their chains, values as text and from text, localization (`.int`) files as DumpInt writes them (`localization`, `dump_int`), classes read from packages (`CompiledClasses`), their metadata (`ClassInfo`) and which extends which (`ClassIndex`). See [Runtime](#runtime) and [Defaults](#defaults). |
| `crates/usagi-io` | Exporting package data to file formats (`usagi_io`): asset models, adapters from `usagi-pkg`'s types, and writers. See [Exporting](#exporting). |
| `crates/usagi-compiler` | `usagi_compiler`, the UnrealScript compiler, ported from UCC (`Editor/Src/UnScrCom.cpp`): a mod's packages from source (`Make::package`, behind `usagi build --compiler=usagi`; `Builder` makes a package's classes, declarations, code and defaults, and `compile_function` a function's syntax tree to the `Expr`s UCC writes), against the game's compiled packages; packages compiled before, used again when nothing they were made from has changed (`cache.rs`, `Make::with_cache`); and `usagi-compile`, a binary for trying it out. See [`docs/COMPILER.md`](docs/COMPILER.md#progress). |
| `crates/usagi-tui` | `usagi-tui`, a terminal UI (ratatui) for browsing a game's packages and classes: the runtime's first client. See [The TUI](#the-tui). |
| `crates/usagi-cli` | The `usagi` binary: `parse`, `lint` (and `lint rule`), `format` (in `src/format.rs`), `lsp` (which runs `usagi-lsp`), `build` (in `src/build/`), `pkg` (in `src/pkg/`; `pkg obj` in `obj.rs` and `pkg obj --code` in `code.rs`, `pkg defaults` in `defaults.rs`, `pkg dumpint` in `dumpint.rs`, `pkg export` in `export.rs`, `pkg import-texture` in `import_texture.rs`, `pkg new` in `new.rs`, and `pkg diff` in `diff.rs`; a game's `Paths` are found by `usagi_runtime::Game`). Its tests are in `tests/cli.rs` (and `tests/import_texture.rs` and `tests/code.rs`, which build a game with `usagi-pkg`'s test builder). |
| `crates/usagi-config` | `usagi_config`: configuration files (`usagi.toml`), found from a folder, merged with a mod's own and with command-line flags (`Settings`), for the CLI and the language server. See [`docs/CLI.md`](docs/CLI.md#configuration). |
| `crates/usagi-lsp` | `usagi_lsp`, the language server that `usagi lsp` runs. See [The language server](#the-language-server). |
| `editors/vscode` | A VS Code extension that runs `usagi lsp`, for trying the language server out. See [The language server](#the-language-server). |

Paths below are relative to `crates/usagi-core`.

| Path | Contents |
|---|---|
| `src/UnrealScript.pest` | The grammar (pest). |
| `src/parser.rs` | Builds the AST from the grammar's parse tree; `parse_program`/`parse_program_with`. |
| `src/ast.rs` | The AST. |
| `src/symbols.rs` | The per-file symbol table: declarations, scopes and resolved references. |
| `src/visitor.rs` | The lint checks. |
| `src/lint.rs` | The lint registry (codes, names, categories, severities) and `LintSelection`. |
| `src/type_check.rs` | Types for the type-checking lints (C025, S024): a value's type from the symbol table's `Operand`s (literals, operators as the overload UCC picks, `Spawn`, `Outer`), and whether it fits a place (`fit`), as UCC's `MatchesType` and `ConversionCost`. Only types known for sure. UCC's surprising rules are in [`docs/UCC_TYPE_QUIRKS.md`](docs/UCC_TYPE_QUIRKS.md): add one when a check turns one up. |
| `src/operators.rs` | `Precedences`: how loosely each binary operator binds, from the operators a class can use (`usagi_runtime::OperatorTable`) or the stock `Object` table; the parser groups expressions by it (`parse_program_with_precedences`). |
| `src/defaults.rs` | Classes' defaults from source: `SourceClasses`, the project as a `usagi_runtime::ClassSource`, with a `ClassLibrary` for the classes it extends but doesn't have. |
| `src/project_refs.rs` | The index of uses a rename needs (`uses`, `Subject`, `Uses`): every use in the project of a declaration or a class, and what can't be told apart. See [`docs/RENAME.md`](docs/RENAME.md). |
| `src/project_lint.rs` | The lints that look at other classes, run on the project once it's indexed (`lint_in` with a `Context` they share). |
| `src/suppression.rs` | Suppression comments (`// usagi: ignore[S008]`, `// usagi: ignore-file[...]`), applied in `parse_program_with`. |
| `src/lexer.rs` | A lexer that never fails (`lex`, `is_keyword`), for highlighting text the parser may reject. |
| `src/format/` | The formatter (see [`docs/FORMATTING.md`](docs/FORMATTING.md)). `printer.rs` prints a program in the house style, breaking lines that are too long and placing comments by their positions; `normalize.rs` undoes the changes formatting may make, so `format::equivalent` can check that a formatted file is the same program. |
| `tests/` | Integration tests. `tests/lints.rs` covers the lints, `tests/symbols.rs` the symbol table, and `tests/formatter.rs` and `tests/format.rs` the formatter's output and its safety check. `tests/lexer.rs`, ignored, checks the lexer on a corpus (`USAGI_LEXER_CORPUS`). |

The engine's source (UT2004 build 3369) is checked out next to this
repository, at `../UT2k4_v3369` (`Core/`, `Engine/`, `Editor/`, ...). The
documents cite it by path within it (`Core/Src/UnLinker.cpp`): read it to
check what the engine does, and take flags' values (`CPF_`, `CLASS_`, `RF_`,
`PKG_`) from its headers (`Core/Inc/UnObjBas.h`) rather than from memory.
It's read-only.

`defaultproperties` blocks aren't parsed by the grammar. They are parsed by the
`t3d` crate (on crates.io).

## Commands

```sh
cargo build --workspace --all-targets   # should finish with no warnings
cargo test --workspace      # all tests
cargo fmt
cargo llvm-cov --summary-only   # test coverage (needs cargo-llvm-cov)
```

`src/parser.rs` and `src/visitor.rs` have 100% line, region and function
coverage from the tests alone (not counting the corpus). Keep it that way: test
every new branch, and when the grammar makes a branch impossible, restructure
the code (e.g. an infallible helper, or `expect` stating the guarantee) rather
than leaving a branch that no test can reach.

Validate parser and lint changes against a large body of real UnrealScript
(such as a UE2 game's source tree):

```sh
cargo build --release -p usagi-cli
cd <root>
usagi parse --no-config --format quiet --statistics .   # every file should parse
usagi lint --no-config --format tsv . > lints.tsv       # then diff against a previous run
```

Every file should still parse. Shipped engine code is treated as read-only:
if it doesn't parse, fix the parser, not the code. Source files may be
single-byte (Latin-1, as UCC reads them) or UTF-16, not UTF-8; see
`crates/usagi-core/src/source.rs`.

## Paths and separators

Tests and code must not depend on `/` or `\` being the platform's separator
(CI runs on Windows too). Build paths with `Path::join`/`PathBuf` rather than
by formatting strings, and when a command echoes a path it was given, expect
it exactly as given (don't rebuild it with `join` in an assertion, which
yields backslashes on Windows). Where a path must be compared or printed in a
fixed form, normalise it explicitly (e.g. `Path::components`, or replacing
`\\` with `/`) instead of assuming one separator.

## Permissive parsing

UE2 accepts code that a strict reading of UnrealScript rejects, and legacy code
relies on it. [`docs/PERMISSIVE_PARSING.md`](docs/PERMISSIVE_PARSING.md) lists
every such rule. It covers both recovered problems, which strict mode rejects,
and quirks that are accepted silently, and it explains how to add a new rule.
**Keep it up to date:** whenever the parser starts accepting or recovering
from something new, add it to that document in the same change, together with
a regression test in `tests/programs.rs`.

## The CLI

**Keep [`docs/CLI.md`](docs/CLI.md) up to date.** It documents every command,
flag, output format, exit code and configuration setting of `usagi`. Update it
in the same change as the CLI, and add a test to
`crates/usagi-cli/tests/cli.rs`.

### `usagi build`

`src/build/` holds the build command: `mod.rs` (the steps, in order, for a
mod or for the game itself without one, and the `build.locked` checks; UE2
`.ini` files, and how a mod's `Default.ini` changes the game's, are
`usagi_runtime::ini`), `ucc.rs` (running UCC, and its DumpInt with `--ucc-dumpint`),
`localization.rs` (exporting localization in-process, with
`usagi_runtime::dump_int`), `diagnostic.rs` (rewriting UCC's errors as
`path:line: error: message`, with paths on this machine), `progress.rs` (what the build prints: plain lines,
or live progress bars on a terminal, following UCC's output), `lock.rs` (the build lock, an OS lock on `<root>/.usagi-build.lock` so that one build at a time runs in a game directory), `manifest.rs` (the `.usagi-build.toml` record) and
`version.rs` (the generated version class). Its CLI tests run a fake
`UCC.exe`, a shell script run by `sh` in place of Wine, that imitates what the
real one does to the file system with `-mod=` and with `-ini=`, including its
quirks (see `FAKE_UCC` in `tests/cli.rs`); the packages it compiles are copies
of real ones (`fake_packages`), so that their localization can be exported. Unlike the real one, it matches
package file names case-sensitively. When UCC turns out to behave differently, change the fake to
match and add a test.

A build changes the game directory: it deletes and moves packages, rewrites
`<Mod>.ini`, writes the version class, and without a mod, recompiles packages
in the game's own `System` folder. Never try out a build on a real game
install; use a scratch copy (copy `System/Default.ini`, the mod's `System`
folder and the `.ini` files, and symlink the source package folders).

Releases are built by `.github/workflows/release.yml` when a `v*` tag is
pushed. It also publishes `usagi-pkg`, `usagi-runtime`, `usagi-core`,
`usagi-io`, `usagi-compiler`, `usagi-config`, `usagi-lsp` and then
`usagi-cli` to crates.io, and attaches the VS Code extension's `.vsix`
(packaged by `.github/workflows/vscode.yml`) to the release. So before
tagging, set `version` in the root `Cargo.toml` to match the tag, and the
`usagi-pkg`, `usagi-runtime`, `usagi-core`, `usagi-io`, `usagi-compiler`,
`usagi-config` and `usagi-lsp` dependencies' `version` in the crates'
`Cargo.toml` files (`usagi-runtime`, `usagi-core`, `usagi-io`,
`usagi-compiler`, `usagi-config`, `usagi-lsp` and `usagi-cli`) to the same,
and `version` in `editors/vscode/package.json`.

## Don't hard-code what the packages say

Take values from the game's compiled packages through the runtime, not from
tables written into usagi: enum values and their names (`ELODSet`, found by
`Enum::find` from a property's declaration), property names, types, layouts
and defaults, class chains, flags a class or property declares, and the file
format of a game (`pkg new` reads it from `Engine`). A game or mod can differ
from the engine's source, and a table copied from it goes stale without
notice. Hard-code only what the engine itself fixes and the packages can't
say (the file format's own constants, `CPF_`/`RF_` flag values from the
engine's headers, the classes it declares in C++ alone in `usagi-pkg`'s
`native.rs`), and cite the engine source where you do.

## Packages

`crates/usagi-pkg` reads UE2 package files. **Keep
[`docs/PACKAGE_FORMAT.md`](docs/PACKAGE_FORMAT.md) up to date:** it documents
the binary format, with references to the engine source, and the crate
follows it. When the crate reads something new, or turns out to differ from the
document, update the document in the same change.

| Path | Contents |
|---|---|
| `src/summary.rs` | The package summary (`Summary`), its GUID and generations. |
| `src/tables.rs` | The name, import and export tables, object references (`ObjectRef`), and the checks the engine would fail on. |
| `src/flags.rs` | Package flags and object flags. |
| `src/uz2.rs` | Decompressing and compressing `.uz2` files. |
| `src/edit.rs` | Changing package files in place (`set_package_flags`). |
| `src/properties.rs` | Objects' tagged properties (`Package::properties`), read by their declarations when they can be found, and their values as T3D. |
| `src/archive.rs` | `Archive` and `Serialize`: native data read and written by one function per type, as the engine does (`Loader`, `Saver`), `FString` and `LazyArray`. |
| `src/class.rs` | Classes, states, functions, structs, property declarations, enums, constants and text buffers (`Package::class`, `Package::read_native`). |
| `src/script.rs` | UnrealScript bytecode (`Script`, `Expr`), and where each expression is in memory (`Script::offsets`). |
| `src/disasm.rs` | Bytecode disassembled (`disassemble`, `Listing`, `Node`): read again as the engine runs it, with jump targets as labels and natives by the functions `Packages::natives` finds. See [Disassembly](docs/PACKAGE_FORMAT.md#disassembly). |
| `src/declaration.rs` | What a class or script object declares, as named values, and its code's lines, for `pkg diff` (`diff::declaration`). |
| `src/level.rs` | Levels' native data (`Level`, `Url`): the actor list, URL, model and text blocks. |
| `src/geometry.rs` | Brushes' polygons' native data (`Polys`, `Poly`, `Vector`). |
| `src/bsp.rs` | Models' native data: a brush's or a level's BSP (`Model`, with its nodes, surfaces, zones, sections and light maps). |
| `src/karma.rs` | Karma physics properties' native data (`KMeshProps`: mass and collision shapes). |
| `src/static_mesh.rs` | Static meshes' native data (`StaticMesh`, with its sections, streams, kDOP tree and raw triangles), static mesh instances' lighting, convex volumes and vertex-animated meshes (`VertMesh`). |
| `src/terrain.rs` | Terrain sectors' and terrains' native data (`TerrainSector`, `TerrainInfo`). |
| `src/mesh.rs` | Skeletal meshes' and animations' native data (`SkeletalMesh` with its `LodMesh` and `Primitive`, `MeshAnimation`). |
| `src/media.rs` | Textures', palettes', sounds' and sound groups' native data (`Texture`, `Mipmap`, `TextureFormat`, `TextureSpec` and `Texture::problems`: what the engine requires of a texture, `Palette`, `Sound`, `SoundGroup`, `ProceduralSound`, `Font`). |
| `src/diff.rs` | Comparing two versions of a package (`diff`, `diff_with`), for `pkg diff`: script objects by what they declare and by their code. |
| `src/native.rs` | Classes the engine declares in C++ alone (`NATIVE_CLASSES`: `StaticMesh` and its superclass), with their properties, structs and defaults, which `Packages` uses for a class no package exports (`StructRef::Native`). Add one with an entry, citing its `StaticConstructor`. |
| `src/volatile.rs` | Properties whose saved value the engine never uses (`VOLATILE_PROPERTIES`), which `pkg diff` shows only with `--all`. Add one with a row in its table, citing where in the engine's source the value is worked out. |
| `src/packages.rs` | `Packages`: finding packages by a game's `Paths`, resolving imports, and finding properties' declarations. |
| `src/tagged.rs` | `write_properties`: tagged properties written as the engine writes them, with names from a `Names` (see [Writing tagged properties](docs/PACKAGE_FORMAT.md#writing-tagged-properties)). |
| `src/editor.rs` | `PackageEditor`: adds names, imports and exports to a package and writes it again, every export through its type, or gives the package as it is so far (`snapshot`, remaking only what changed; see [Changing a package](docs/PACKAGE_FORMAT.md#changing-a-package)). |
| `src/resave.rs` | `Package::resave`: an export's data written again as it would be at another offset, through the types that read it. Never copies data it can't read with a type (see [Writing an export's data again](docs/PACKAGE_FORMAT.md#writing-an-exports-data-again)). |
| `src/pattern.rs` | Object references and globs (`ObjectPattern`), and finding the objects they match. |
| `src/package.rs` | `Package`: reads a file (decompressing a `.uz2`) into memory, opens it (`Package::open`: the tables now, the data when it's first needed; what `Packages` does), or maps it (`Package::map`, `unsafe`: the file mustn't change while it's mapped, and on Windows can't be replaced meanwhile; only `pkg export` uses it), keeps its exports' data, looks up names, paths, outers and references, and writes the package back (`to_bytes`; see [Writing a package](docs/PACKAGE_FORMAT.md#writing-a-package)). |
| `src/reader.rs` | The byte cursor: integers, compact indices and strings. |
| `src/error.rs` | `Error`. |
| `tests/` | Integration tests (`tests/write.rs` for writing; `tests/resave.rs` for `resave`; `tests/tagged.rs` for `write_properties`; `tests/editor.rs` for `PackageEditor`; `tests/corpus.rs`, ignored, writes a real game's packages and exports back and compares them, with `USAGI_PKG_CORPUS`); `tests/common/mod.rs` writes packages (summary, tables and data) and `.uz2` files, and `tests/common/builder.rs` builds packages whose classes, properties and objects refer to each other. |

Read the package exactly as the engine does (`ULinkerLoad` in
`Core/Src/UnLinker.cpp`), including what it accepts that looks wrong, and
reject only what it would fail on. The crate has 100% line, region and
function coverage from its own tests (`cargo llvm-cov --summary-only -p
usagi-pkg --all-features`); keep it that way, as for the parser.

Objects are addressed UnrealScript-style, as the SDK and UnrealScript do:
`Class'Package.Group.Name'` (e.g. `Texture'MyPkg.Walls.Brick'`). Use this
form wherever the CLI prints an object reference. Where it takes one, the
class is optional (`MyPkg.Walls.Brick`), since the path alone identifies the
object.

Tests write their packages as bytes: there are no game files in the
repository. Check changes against a real game's packages (every one should
read) on a local install, which is read-only: never write to it.

**Don't pull from Git LFS when testing** unless explicitly asked to: our LFS
bandwidth is very limited. A game or mod repository may keep its packages in
LFS; use the files already checked out, and don't run anything that fetches
LFS objects (`git lfs pull`/`fetch`, a checkout of other revisions, or
`usagi pkg diff --online`). `usagi pkg diff` is offline by default: it reads
only LFS objects already in the local cache, and fails rather than download
one.

## Runtime

`crates/usagi-runtime` is the library an SDK is built on, as
[`docs/RUNTIME.md`](docs/RUNTIME.md) designs: it reads classes and objects
from compiled packages through `usagi-pkg`, never from source. **Keep that
document up to date**, as it marks what's built. It depends on `usagi-pkg`
and on nothing else of ours; `usagi-core` depends on it.

| Path | Contents |
|---|---|
| `src/types.rs` | Properties' types and the layouts of classes and structs (`Type`, `Property`, `Layout`), with each property's category, comment and declaring class. |
| `src/value.rs` | Values (`Value`, `Values`), compared as the engine compares them. |
| `src/defaults.rs` | `ClassSource`, `ClassLibrary` and `Defaults`. |
| `src/compiled.rs` | `CompiledClasses`: a set of packages as a `ClassSource`, with classes' layouts from their declarations and their own defaults from their tagged properties, and those of classes declared in C++ (`native_layout`, `native_defaults`). |
| `src/conversion.rs` | `conversion`: UCC's table of conversions between base types (`GConversions`), which ones it makes without a cast, and which truncate. The compiler and the type-checking lints share it. |
| `src/operators.rs` | `OperatorTable`: the operators a class can use, read from compiled classes' functions in UCC's lookup order (`CompiledClasses::operators`), and the precedence UCC gives each symbol. |
| `src/class.rs` | `ClassInfo` (a class's flags, config name, hidden categories, ...) and `ClassIndex` (every class in some packages, and its subclasses). |
| `src/text.rs`, `src/import.rs` | Values as text and from text. |
| `src/tags.rs` | Values from tags alone (`tag_values`), for tags no declaration reads, and values as tags (`changed_tags`), for writing. |
| `src/localization.rs` | `.int` files and an object's localized properties. |
| `src/dumpint.rs` | A package's localization file, as DumpInt exports it (`dump_int`): which objects, and their values. |
| `src/ini.rs` | UE2 `.ini` files (`Ini`), and how a mod's `Default.ini` changes the game's (`apply`, `sync_arrays`). |
| `src/game.rs` | `Game`: a game's or mod's folders and its `Paths`, from its `System/Default.ini`; `find_ci`, finding a file in any case as Windows does. |
| `tests/` | Integration tests. Those that need packages build them with `usagi-pkg`'s `tests/common` builder, included by path. |

## The language server

`crates/usagi-lsp` is a language server for editors, which `usagi lsp`
runs. It's built on `lsp-server` and `lsp-types`, with no async runtime, and
reads the configuration through `usagi-config`, as the CLI does. **Keep
[`docs/LANGUAGE_SERVER.md`](docs/LANGUAGE_SERVER.md) up to date:** it
designs the server and marks what's built.

| Path | Contents |
|---|---|
| `lib.rs` | Initializing, the server's capabilities, and `file:` URIs as paths. |
| `server.rs` | The main loop: the open documents, waiting for a pause after a change, publishing diagnostics, and code actions. |
| `worker.rs` | The worker thread, with the parser's large stack: parsing and formatting, and each configuration it has loaded. |
| `analysis.rs` | A document's problems, as `usagi lint` would report them, and where a syntax error is shown. |
| `document.rs` | A document's text, its changes, and byte offsets as LSP positions (UTF-16). |
| `classes.rs` | Names a document's table can't resolve, looked up in the project's source on a thread of its own: an index of class files by name, classes parsed when a lookup walks into them, and a small `Project` of them. |
| `navigation.rs` | A document's last tree (`Tree`), and hover, go-to-definition and references within it, through the edits since. |
| `edits.rs` | The edits made to a document since its last tree, to move the tree's spans to the text as it is now. |
| `project.rs` | The lints that need the project, run on a document after each parse on a thread of their own, against an index of every class in the game's source, with the document's own table in its file's place; and inlay hints (arguments' names at calls) from the same index. |
| `members.rs` | Completion of names in code: what the name being typed is of (after a dot, the expression before it), and the function's locals, found with the lexer; and the items, from the last tree and the project's source, on the lookups thread, with their details for `completionItem/resolve`. |
| `completion.rs` | Where completion applies (the object reference the cursor is in, found with the lexer), and the packages thread, which answers completions there and hovers over an object's path. |
| `objects.rs` | Hover over an object's path: the objects it stands for, and its preview (`usagi_io::preview`), as a PNG in a `data:` URI. |
| `library.rs` | The games' packages for completion and hover: each game's `Packages`, made again when its packages change, the groups and objects under a path, the objects a reference stands for, and which classes extend which. |
| `signature.rs` | Signature help: the call the cursor is in, found with the lexer, and the function's declaration as the signature, with its parameters' ranges. |
| `semantic.rs` | Highlighting: the lexer's tokens, with names coloured from the last tree's symbol table (`Names`). |
| `tests.rs` | The server driven over an in-memory connection, as an editor drives it. |

The extension in `editors/vscode` is plain JavaScript, with no build step.
`.github/workflows/vscode.yml` packages it as a `.vsix` whenever it changes.
See its README.

## The TUI

`crates/usagi-tui` is a terminal UI built with ratatui, used to try the
runtime's API out as it's built. **Keep [`docs/TUI.md`](docs/TUI.md) up to
date:** it documents its panes, what they show and its keys. It has no
logic another tool would want: when it needs some, add it to the runtime
(or `usagi-io`) and use it from there. It isn't published or released.

| Path | Contents |
|---|---|
| `src/main.rs` | Arguments, the terminal and the event loop. |
| `src/app.rs` | `App`: the tabs, the keys that work everywhere (tabs, panes, `/` search, `f` filter, Backspace back, help), and the header and status line. |
| `src/packages.rs`, `src/classes.rs` | The two tabs. |
| `src/details.rs` | The details pane: a package's summary and tables, an object's or class's properties, T3D and preview. |
| `src/model.rs` | What the details show, as plain data (property rows grouped by category, tables), from the runtime. |
| `src/tree.rs` | A tree that folds, filters and searches, for the package list, objects and classes. |
| `src/text.rs` | A `TextBuffer`'s text (a class's source), with line numbers, scrolled and searched. |
| `src/fold.rs` | `FoldList`: rows of names and values that fold open, follow references and jumps, and find, for native data's details. |
| `src/code.rs` | A function's or state's details: its code (`usagi_pkg::disasm`) as a tree that folds, what it declares, and its properties. |
| `src/meshes.rs` | Native data as tabs (`Tabbed`): a skeletal mesh's summary, skeleton and tags; an animation's summary, sequences and bones; a model's summary; Karma properties' mass and shapes; a static mesh's summary, sections and collision; a static mesh instance's lighting; a convex volume's faces; a vertex-animated mesh's summary and sequences; a terrain sector's summary; and their properties. |
| `src/polys.rs` | A `Polys` object (a brush's polygons): a summary, and each polygon folding open to its fields and vertices. |
| `src/preview.rs` | Textures' pixels, drawn with half-blocks, and sounds' details, played with an external player. |
| `tests/app.rs` | The app driven by keys on a game built with `usagi-pkg`'s test builder, drawn to a `TestBackend`. |

Check changes on a real game, read-only: run it in a detached tmux session
(`tmux new-session -d -x 150 -y 40 "usagi-tui <game>"`), drive it with
`tmux send-keys` and read the screen with `tmux capture-pane -p` (`-e` for
colours). Don't play sounds while testing that way.

## Defaults

`crates/usagi-runtime` works out classes' default properties, the same way
from packages (`usagi-pkg`) and from source (`usagi-core`), as
[`docs/DEFAULTS.md`](docs/DEFAULTS.md) describes. **Keep that document up to
date:** it states the engine's rules (loading, saving, comparing, importing
and exporting values), with references to the engine's source, and the code
follows them. When usagi turns out to differ from the engine, change both,
with a test. `usagi-runtime` keeps 100% coverage (`cargo llvm-cov
--summary-only -p usagi-runtime`), as do `usagi-core/src/defaults.rs` and
`usagi-core/src/project_lint.rs`.

Check changes on real classes, as the document's checks do: a package's
classes' defaults should give back exactly their tags (`Values::changes`),
source's defaults should match its compiled packages' (Red Orchestra
with Darkest Hour has both), and `usagi pkg dumpint` should write the same
files as UCC's DumpInt (run on a scratch copy of the game, never the
install). Never write to the game's or the corpus's files:
apply R019's fixes to a copy.

## Exporting

`crates/usagi-io` turns objects' native data into common file formats, as
[`docs/ASSET_PIPELINE.md`](docs/ASSET_PIPELINE.md) designs: adapters turn
`usagi-pkg`'s types into a few game-independent asset models (`Audio`,
`Image`), a `Writer` writes a model to one format (`WavWriter`,
`PngWriter`, `TgaWriter`, `DdsWriter`), refusing an asset it can't hold
without loss, and a `Reader` reads one from a format (`TgaReader`). `usagi pkg export` uses them, and writes objects
with no format as `.bin`. Keep it free of `usagi-cli`, and keep its 100%
coverage (`cargo llvm-cov --summary-only -p usagi-io`).

| Path | Contents |
|---|---|
| `src/lib.rs` | The `Writer` and `Reader` traits, `Refused` and `Unusable`. |
| `src/audio.rs` | `Audio`, from a `Sound`, and `WavWriter`. |
| `src/image.rs` | `Image`, from a `Texture` (and its `Palette`), or from a texture object in a package (`Image::from_texture_object`), compressing it to DXT (`Image::compress`), scaled to show (`Image::thumbnail`), `PngWriter`, `TgaWriter` and `DdsWriter`, and `TgaReader` and `DdsReader`. |
| `src/texture.rs` | Making a texture from an `Image` (`texture_from_image`, `Image::with_mipmaps`, `Image::mip_zero`) and adding it to a package (`import_texture`). |
| `src/dxt.rs` | Decoding and encoding DXT1, DXT3 and DXT5 blocks. |
| `src/preview.rs` | What an object looks like (`preview`, `Preview`): a line about it and its picture, by its class (`PREVIEWERS`, one row per class that has one; for now, `Engine.Texture`), for the language server's hover. |

## Formatting

**Keep [`docs/FORMATTING.md`](docs/FORMATTING.md) up to date.** It lists every
formatting rule, and the formatter follows it. Formatting must never change
what the code means: `format_text` checks every result with
`format::equivalent`, and anything the formatter may change has to be undone
by `format/normalize.rs`. A formatting rule has a test in
`tests/formatter.rs`, and `src/format/` keeps 100% coverage. Check changes on
the corpus: every file should format, the output should be the same program,
and formatting it again should change nothing.

## Static analysis

**Keep [`docs/STATIC_ANALYSIS.md`](docs/STATIC_ANALYSIS.md) up to date.** It lists every
kind of static analysis warning: code, name, severity and what it reports,
including notable exemptions. Update it in the same change whenever a lint is
added, removed or renamed, or when what it reports or exempts changes. The
`every_lint_is_documented` test in `tests/lints.rs` fails if a lint is missing
from the list, or if the list has a code that no longer exists.

To add a lint:

1. Add it to the `lints!` table in `src/lint.rs` with the next free code in
   its category (`C` correctness, `S` suspicious, `P` performance,
   `R` redundancy, `N` naming, `D` documentation), a kebab-case name, a severity
   whether its problems have a fix (`Always`, `Sometimes` or `Never`) and a
   one-line summary. Codes are stable, so never reuse or renumber one.
2. Report it from `src/visitor.rs` with `visitor.report(Lint::..., message, span)`,
   or `visitor.report_with_fix(...)` with a `Fix` (see `src/fix.rs`). A safe
   fix must never change what the code does, or lose or orphan a comment:
   use `visitor.deletion(...)`, which offers no fix when a comment is on the
   deleted lines, and `visitor.has_comment_in(...)`; test it with `assert_fix` in
   `tests/lints.rs`, and check it on a copy of the corpus with `usagi lint
   --diff` and `--fix`, never on the corpus itself.
   Make the span cover only the offending text. For anything that depends on
   names, use the symbol table (`visitor.symbols`). Names the table can't
   resolve, such as inherited members, are unknown, not errors.
3. Add tests to `tests/lints.rs` for code that should and shouldn't trigger the lint.
4. Run the corpus with `--lints`, read through the hits, and add exemptions
   for false positives (with a test for each).
5. Add the lint to `docs/STATIC_ANALYSIS.md`.
