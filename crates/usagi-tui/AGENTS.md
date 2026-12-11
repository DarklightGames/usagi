# usagi-tui

A terminal UI (ratatui) for browsing a game's packages and classes, used to
try the runtime's API out as it's built. `docs/TUI.md` documents its panes
and keys. It holds no logic another tool would want: when it needs some, add
it to `usagi-runtime` or `usagi-io` and use it from there.

| Path | Contents |
|---|---|
| `src/main.rs` | Arguments, the terminal, the event loop. |
| `src/lib.rs` | The library the binary and the tests share. |
| `src/data.rs` | The game shown: its packages, classes and defaults, through the runtime. |
| `src/ui.rs` | Styles and widgets the panes share. |
| `src/app.rs` | `App`: tabs, global keys (tabs, panes, `/` search, `f` filter, Backspace, help), header and status line. |
| `src/packages.rs`, `src/classes.rs` | The two tabs. |
| `src/details.rs` | The details pane: package summary and tables, properties, T3D, preview. |
| `src/model.rs` | What the details show, as plain data, from the runtime. |
| `src/tree.rs` | A tree that folds, filters and searches. |
| `src/text.rs` | A class's source, with line numbers, scrolling and search. |
| `src/fold.rs` | `FoldList`: foldable name/value rows for native data. |
| `src/code.rs` | A function's or state's code (`usagi_pkg::disasm`) as a foldable tree. |
| `src/meshes.rs` | Native data as tabs (`Tabbed`): meshes, animations, models, Karma, static meshes, convex volumes, terrain. |
| `src/polys.rs` | A brush's polygons. |
| `src/preview.rs` | Textures drawn with half-blocks; sounds played with an external player. |
| `tests/app.rs` | The app driven by keys on a built game, drawn to a `TestBackend`. |

## Trying it on a real game

Run it read-only in a detached tmux session, drive it with `send-keys` and
read the screen with `capture-pane` (`-e` for colours). Don't play sounds
while testing this way.

```sh
tmux new-session -d -x 150 -y 40 "usagi-tui <game>"
tmux send-keys ... ; tmux capture-pane -p
```
