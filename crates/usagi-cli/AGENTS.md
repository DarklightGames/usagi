# usagi-cli

The `usagi` binary. Every command, flag, output format, exit code and
setting is documented in `docs/CLI.md`; update it with the CLI, and add a
test to `tests/cli.rs`. Configuration comes from `usagi-config`, and a
game's `Paths` from `usagi_runtime::Game`.

| Command | Where |
|---|---|
| Arguments | `src/cli.rs` |
| `parse`, `lint` (and `lint rule`) | `src/main.rs`; one file in `check.rs`, finding files in `discover.rs`, the project index in `project.rs`, printing in `output.rs`, `--add-ignore` in `suppress.rs` |
| `graph` | `src/graph.rs` |
| `format` | `src/format.rs` |
| `lsp` | runs `usagi-lsp` |
| `build` | `src/build/` (below) |
| `pkg` | `src/pkg/`: `obj.rs` (`pkg obj`), `code.rs` (`pkg obj --code`), `defaults.rs`, `dumpint.rs`, `export.rs`, `import_texture.rs`, `new.rs`, `diff.rs` |

Tests are in `tests/cli.rs`. The others build a game with `usagi-pkg`'s test
builder: `code.rs` (`pkg obj --code`), `import_texture.rs`, `diff_outside.rs`
(`pkg diff` of a copy outside the game), `ucl.rs` (a build's `.ucl` files and a
mod's first configuration), `object_references.rs` (S025 and
C026) and `precedences.rs` (grouping by the game's operators).

## `usagi build`

| File | Contents |
|---|---|
| `mod.rs` | The steps, in order, for a mod or for the game itself, and the `build.locked` checks. |
| `ucc.rs` | Running UCC, and its DumpInt with `--ucc-dumpint`. |
| `localization.rs` | Exporting localization in-process (`usagi_runtime::dump_int`). |
| `ucl.rs` | With usagi's compiler, recording the compiled packages in `.ucl` files (`usagi_runtime::ucl`). |
| `diagnostic.rs` | UCC's errors rewritten as `path:line: error: message`, with local paths. |
| `progress.rs` | Output: plain lines, or live progress bars on a terminal. |
| `lock.rs` | An OS lock on `<root>/.usagi-build.lock`: one build at a time per game directory. |
| `manifest.rs` | The `.usagi-build.toml` record. |
| `version.rs` | The generated version class. |

UE2 `.ini` handling (including how a mod's `Default.ini` changes the game's)
is in `usagi_runtime::ini`.

The build tests run a fake `UCC.exe` (`FAKE_UCC` in `tests/cli.rs`): a shell
script run by `sh` in place of Wine that imitates what the real one does to
the file system with `-mod=` and `-ini=`, quirks included. The packages it
"compiles" are copies of real ones (`fake_packages`), so their localization
can be exported. Unlike the real UCC, it matches file names case-sensitively.
When UCC turns out to behave differently, change the fake to match and add a
test.

**Never try a build on a real game install.** A build deletes and moves
packages, rewrites `<Mod>.ini`, writes the version class, and without a mod
recompiles packages in the game's own `System` folder. Use a scratch copy:
copy `System/Default.ini`, the mod's `System` folder and the `.ini` files,
and symlink the source package folders.
