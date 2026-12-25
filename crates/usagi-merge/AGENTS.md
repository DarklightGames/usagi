# usagi-merge

Merges two versions of a package object by object, as a git mergetool or on
its own, with a terminal UI (ratatui). `docs/MERGE.md` documents how it
merges, its group rules, keys, options and plan files: update it with any
change to them.

The merge itself is the library (`src/lib.rs` and everything but `src/tui/`
and `src/main.rs`), tested without a terminal. What it compares and writes
comes from `usagi-pkg` (`diff`, `PackageEditor::compose`,
`Packages::references`): a change to how objects are compared or written
belongs there, with its tests.

Which objects go in which group is data, not code: `src/groups.toml`, read by
`src/groups.rs`. Change the groups there (or in a repository's
`usagi-merge.toml`), not by matching classes in Rust.

| Path | Contents |
|---|---|
| `src/main.rs` | Arguments; the mergetool, standalone, `--revisions` and `--apply` runs; plan files saved and read. |
| `src/model.rs` | `Merge`: the three-way (or two-way) comparison, each object's outcome and group, object ids and the references between objects. |
| `src/animation.rs` | Animation sets split into their sequences: each sequence that differs is an object, and the set is written again from the sequences chosen. |
| `src/groups.rs`, `src/groups.toml` | `Rules`: the group rules and the built-in ones. |
| `src/choices.rs` | `Choices` (package, group, object), what each object resolves to, broken references; `History` for undo. |
| `src/write.rs` | The merged package: `summary`, `write` (one side's file, or `PackageEditor::compose`). |
| `src/plan.rs` | `Plan`: the choices as JSON. |
| `src/git.rs` | `Repo`: conflicted packages and their stages, the LFS cache, downloading, `git add`, `--install`. |
| `src/tui/mod.rs` | The conflict list, the download screen, waiting with a spinner, the loop around the view. |
| `src/tui/view.rs` | `View`: the groups and objects panes, selections, an object's versions, the write screen. |
| `src/tui/style.rs` | The colours, each with one meaning. |
| `tests/merge.rs` | The merge on packages built as bytes (`usagi-pkg`'s `tests/common`), rules, plans, and git in a temporary repository. |

## Trying it on a real game

Don't make conflicts in a game's repository or write to it. `--revisions BASE
OURS THEIRS PATH -o OUT` merges versions from the local LFS cache into a
scratch file, and `--apply` with `--package`, `--group` and `--object` runs it
without the view. For the view, draw `View` to a `TestBackend` from a scratch
program (see `tests/`), or run it in a detached tmux session.
