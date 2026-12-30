# usagi-runtime

The library an SDK is built on (`docs/RUNTIME.md`): classes and objects read
from compiled packages through `usagi-pkg`, never from source. It depends on
`usagi-pkg` and nothing else of ours. It also works out classes' defaults,
the same way from packages and from source (`usagi-core`), following
`docs/DEFAULTS.md`; when usagi turns out to differ from the engine, change
both, with a test.

| Path | Contents |
|---|---|
| `src/types.rs` | Properties' types and class/struct layouts (`Type`, `Property`, `Layout`). |
| `src/value.rs` | Values (`Value`, `Values`), compared as the engine compares them. |
| `src/defaults.rs` | `ClassSource`, `ClassLibrary`, `Defaults`. |
| `src/compiled.rs` | `CompiledClasses`: packages as a `ClassSource`, including C++-only classes (`native_layout`, `native_defaults`). |
| `src/conversion.rs` | UCC's conversions between base types (`GConversions`), shared by the compiler and the type-checking lints. |
| `src/operators.rs` | `OperatorTable`: the operators a class can use, in UCC's lookup order, and their precedences. |
| `src/class.rs` | `ClassInfo` (flags, config name, hidden categories, ...) and `ClassIndex` (classes and subclasses). |
| `src/text.rs`, `src/import.rs` | Values as text and from text. |
| `src/tags.rs` | Values from tags alone (`tag_values`) and values as tags (`changed_tags`). |
| `src/localization.rs` | `.int` files and objects' localized properties. |
| `src/dumpint.rs` | A package's localization file as DumpInt exports it (`dump_int`). |
| `src/ucl.rs` | The game's cache records (`.ucl` files) of a package, as `ucc make` writes them. |
| `src/ini.rs` | UE2 `.ini` files (`Ini`), and how a mod's `Default.ini` changes the game's (`apply`, `sync_arrays`). |
| `src/game.rs` | `Game`: a game's or mod's folders and `Paths`; `find_ci`, finding a file in any case as Windows does. |
| `tests/` | Integration tests; packages come from `usagi-pkg`'s `tests/common` builder. |

## Checking defaults on real classes

- A package's classes' defaults should give back exactly their tags
  (`Values::changes`).
- Source's defaults should match its compiled packages' (Red Orchestra with
  Darkest Hour has both).
- `usagi pkg dumpint` should write the same files as UCC's DumpInt, run on a
  scratch copy of the game.
