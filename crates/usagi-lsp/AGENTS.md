# usagi-lsp

The language server that `usagi lsp` runs, designed in
`docs/LANGUAGE_SERVER.md` (which marks what's built). It's built on
`lsp-server` and `lsp-types` with no async runtime, and reads configuration
through `usagi-config`, as the CLI does. The VS Code extension that runs it
is in `editors/vscode`.

| Path | Contents |
|---|---|
| `src/lib.rs` | Initializing, capabilities, `file:` URIs as paths. |
| `src/server.rs` | The main loop: open documents, debouncing changes, publishing diagnostics, code actions. |
| `src/worker.rs` | The worker thread (with the parser's large stack): parsing, formatting, loaded configurations. |
| `src/analysis.rs` | A document's problems, as `usagi lint` reports them, and where a syntax error is shown. |
| `src/document.rs` | A document's text, changes, and byte offsets as LSP (UTF-16) positions. |
| `src/edits.rs` | Edits since a document's last tree, to move its spans to the current text. |
| `src/navigation.rs` | The last tree (`Tree`): hover, go-to-definition and references within it. |
| `src/classes.rs` | Names a document can't resolve, looked up in the project's source on their own thread. Tests in `src/classes/tests.rs`. |
| `src/project.rs` | Project-wide lints on each parse, against an index of the game's source; inlay hints for argument names. |
| `src/compiled.rs` | The games' compiled packages for the project lints, read again when they change, and the polling that notices. Tests in `src/compiled/tests.rs`. |
| `src/times.rs` | Files and folders watched by modification time, for `compiled.rs` and `library.rs`. |
| `src/members.rs` | Completion of names in code, and items' details for `completionItem/resolve`. |
| `src/completion.rs` | Completion inside object references, and the packages thread that answers it and hovers over object paths. |
| `src/objects.rs` | Hover over an object's path, with its preview as a PNG `data:` URI. |
| `src/library.rs` | Each game's `Packages` for completion and hover, remade when its packages change. Tests in `src/library/tests.rs`. |
| `src/signature.rs` | Signature help. |
| `src/semantic.rs` | Highlighting: lexer tokens coloured by the symbol table. |
| `src/tests.rs` | The server driven over an in-memory connection, as an editor drives it. |

The extension (`editors/vscode`) is plain JavaScript with no build step;
`.github/workflows/vscode.yml` packages it as a `.vsix` whenever it changes.
See its README.
