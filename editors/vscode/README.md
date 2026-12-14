# usagi for VS Code

An extension that runs usagi's language server (`usagi lsp`) for UnrealScript
(`.uc`) files. It's used to try out the server as it's built (see
[`docs/LANGUAGE_SERVER.md`](https://github.com/DarklightGames/usagi/blob/main/docs/LANGUAGE_SERVER.md)), and isn't
published.

What it gives:

- **Diagnostics.** Syntax errors, recovered problems, and the lints that
  `usagi lint` would report for the file. They come from the same
  configuration (`usagi.toml`), found from the file's folder. That
  includes the lints that look at other classes, such as C022 (a name
  nothing declares): they run against every class in the game's source,
  indexed in the background the first time (a second or two).
- **Quick fixes** for problems whose lint has a fix. A safe fix is the
  preferred one.
- **A "Fix all safe usagi problems" action** (`source.fixAll.usagi`).
- **Format Document**, in the house style (`usagi format`).
- **Completion of object references.** Type `Texture'` to list the
  game's packages, then `.` for a package's groups and then every texture
  in it (or a subclass's objects), whatever group it's in. The group isn't
  inserted, since UCC finds the object without it, unless two objects have
  the same name. The game is the one the file is in (the folder with
  `System/Default.ini`), with the mod `usagi.toml` builds by default
  (`[build] mod`), if it names one.
- **Completion of names in code.** After a dot, the members of what's
  before it: `Other.`, `Level.Game.`, `Pawn.Weapon.`, `Foo(X).`,
  `Friends[0].`, a struct's fields, `default.` (variables), `static.` and
  `class'Pawn'.static.` (static functions), and `Super.`, `Super(Class).` and
  `Global.` (functions). Elsewhere (Ctrl+Space), every name the code can
  use: the function's locals and arguments, the class's members and types,
  the project's classes. Each shows its type (or what a function
  returns) after its name, and the class that declares it. A function is
  inserted with its parentheses. It
  works while the line is half typed, from the last version of the file that
  parsed and the locals the function declares in the text.
- **Hover and Go to Definition (F12)** for names declared in the file,
  inherited from its parents, or members of other classes (`Level.TimeSeconds`),
  and for classes' names (casts, `super(TeamGame)`, `class'Pawn'`), from
  the game's and mod's source. **Find All
  References (Shift+F12)** works within the file. While the file doesn't
  parse, they use the last version that did.
- **Inlay hints** with arguments' names at calls (`Hit(Damage: 3, bFatal:
  true)`), from the functions' declarations in the game's and mod's source.
  VS Code shows them unless `editor.inlayHints.enabled` is off.
- **Highlighting.** It comes from the server, coloured as the
  UnrealScript language service colours it: keywords, comments, strings,
  numbers and types (`int`, `Actor`, `class<Weapon>`) as soon as it
  starts, and names (properties, functions, parameters, locals, ...) once
  the file has parsed. A small grammar marks comments and strings, so
  brackets in them aren't paired.

Files are read as Latin-1 (`files.encoding: iso88591`), as UCC reads them,
unless they start with a UTF-16 byte order mark.

## Installing it

1. Get `usagi` onto the machine VS Code runs on. Either run
   `cargo install --path crates/usagi-cli` from the repository, or take a
   release's binary.
2. Get the extension. Each push that changes this folder runs the *VS Code
   extension* workflow (`.github/workflows/vscode.yml`), which packages it.
   Download the `vscode-extension` artifact from the run's page on GitHub and
   unzip it to get `usagi-<version>.vsix`. A release also has the `.vsix`
   attached.
3. In VS Code, run *Extensions: Install from VSIX...* and choose the file.

The extension runs `usagi` from the `PATH`. To use another executable, such
as `target/debug/usagi` in the repository, set `usagi.server.path`.

The server's log is in the Output panel, under *usagi*. To see every message,
set `usagi.trace.server` to `verbose`. *usagi: Restart Language Server*
restarts it, for example after rebuilding `usagi`.

## Working on it

The extension is plain JavaScript, so it has no build step, but it needs
Node.js for its dependency (`vscode-languageclient`).

1. Run `npm install` in this folder.
2. Open this folder in VS Code and press F5 (*Run Extension*).
   - This builds `usagi` with Cargo.
   - It then opens a second window with the extension loaded, which runs
     `target/debug/usagi lsp`.

## Settings

| Setting | Default | |
|---|---|---|
| `usagi.server.path` | `usagi` | The executable. The `USAGI_SERVER_PATH` environment variable is used when this isn't set. |
| `usagi.server.args` | `[]` | Arguments passed before `lsp`. |
| `usagi.trace.server` | `off` | Log the protocol's messages: `messages` or `verbose`. |

To apply safe fixes and format on save:

```json
"[unrealscript]": {
    "editor.formatOnSave": true,
    "editor.codeActionsOnSave": { "source.fixAll.usagi": "explicit" }
}
```
