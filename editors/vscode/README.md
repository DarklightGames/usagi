# usagi for VS Code

An extension that runs usagi's language server (`usagi lsp`) for UnrealScript
(`.uc`) files. It's used to try out the server as it's built (see
[`docs/LANGUAGE_SERVER.md`](../../docs/LANGUAGE_SERVER.md)), and isn't
published.

What it gives:

- **Diagnostics.** Syntax errors, recovered problems, and the lints that
  `usagi lint` would report for the file. They come from the same
  configuration (`usagi.toml`), found from the file's folder.
- **Quick fixes** for problems whose lint has a fix. A safe fix is the
  preferred one.
- **A "Fix all safe usagi problems" action** (`source.fixAll.usagi`).
- **Format Document**, in the house style (`usagi format`).

Files are read as Latin-1 (`files.encoding: iso88591`), as UCC reads them,
unless they start with a UTF-16 byte order mark.

## Running it from the repository

1. Install Node.js and run `npm install` in this folder.
2. Open this folder (`editors/vscode`) in VS Code and press F5 (*Run
   Extension*).
   - This builds `usagi` with Cargo.
   - It then opens a second window with the extension loaded, which runs
     `target/debug/usagi lsp`.
3. In that window, open a game's or mod's source folder and a `.uc` file.

The server's log is in the Output panel, under *usagi*. To see every message,
set `usagi.trace.server` to `verbose`. *usagi: Restart Language Server*
restarts it, for example after rebuilding.

## Installing it

To install it, run `npm run package` and install the `.vsix` it makes
(*Extensions: Install from VSIX...*). It runs `usagi` from the `PATH`. To use
another executable, set `usagi.server.path`.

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
