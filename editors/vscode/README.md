# usagi for VS Code

UnrealScript support for Unreal Engine 2 games, powered by
[usagi](https://github.com/DarklightGames/usagi). It finds problems in your
code as you type, fixes many of them for you, formats your code, and helps
you find your way around the game's classes.

The extension needs the `usagi` program installed as well (see
[Installing](#installing)).

## Features

- **Errors and warnings as you type.** Syntax errors and usagi's lint
  checks, the same ones `usagi lint` reports, including checks that look
  across your whole project.
- **Quick fixes.** One click fixes many problems, and *Fix all safe usagi
  problems* fixes every safe one in the file at once.
- **Formatting.** *Format Document* tidies your code in a consistent style.
- **Completion.** Suggestions for variables, functions and classes as you
  type, including members after a dot (`Level.Game.`, `default.`,
  `Super.`). Each suggestion shows its type and the class it comes from.
- **Object references.** Type `Texture'` to browse the game's packages and
  pick a texture, sound or other object.
- **Hover and Go to Definition.** See what a name is, and jump to where it's
  declared, even in the game's own classes.
- **Find All References** within the file.
- **Parameter names at calls**, such as `Hit(Damage: 3, bFatal: true)`.
- **Syntax highlighting** for keywords, types, functions, variables and more.

Files are opened with the encoding UnrealScript uses (Latin-1, or UTF-16
when the file says so), so special characters are kept intact.

## Installing

1. Install `usagi` and make sure it's on your `PATH`. Either run
   `cargo install usagi-cli`, or download it for your platform from the
   [releases page](https://github.com/DarklightGames/usagi/releases).
2. Download `usagi-<version>.vsix` from the same release.
3. In VS Code, run *Extensions: Install from VSIX...* and pick the file.

usagi reads your project's settings from `usagi.toml`, found by looking up
from the file you have open.

## Settings

| Setting | Default | |
|---|---|---|
| `usagi.server.path` | `usagi` | Where to find the `usagi` program, if it isn't on your `PATH`. |
| `usagi.server.args` | `[]` | Extra arguments to pass to `usagi`. |
| `usagi.trace.server` | `off` | Log messages between VS Code and usagi, for troubleshooting: `messages` or `verbose`. |

To fix and format files whenever you save:

```json
"[unrealscript]": {
    "editor.formatOnSave": true,
    "editor.codeActionsOnSave": { "source.fixAll.usagi": "explicit" }
}
```

## Troubleshooting

usagi's log is in the Output panel, under *usagi*. After updating `usagi`,
run *usagi: Restart Language Server* to pick up the new version.

## Contributing

To work on the extension, see
[`docs/LANGUAGE_SERVER.md`](https://github.com/DarklightGames/usagi/blob/main/docs/LANGUAGE_SERVER.md).
Install its dependencies with `npm install` in `editors/vscode`, then open
that folder in VS Code and press F5. This builds usagi and opens a window
with the extension loaded.
