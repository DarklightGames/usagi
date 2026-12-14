// @ts-check
// Starts usagi's language server (`usagi lsp`) for UnrealScript files.

const vscode = require("vscode");
const { LanguageClient, TransportKind } = require("vscode-languageclient/node");

/** @type {LanguageClient | undefined} */
let client;

/**
 * The server's command: `usagi.server.path`, or `USAGI_SERVER_PATH`, or
 * `usagi` on the `PATH`.
 * @returns {import("vscode-languageclient/node").Executable}
 */
function serverExecutable() {
  const config = vscode.workspace.getConfiguration("usagi");
  const path =
    config.get("server.path") || process.env.USAGI_SERVER_PATH || "usagi";
  const args = [...config.get("server.args", []), "lsp"];
  return { command: path, args, transport: TransportKind.stdio };
}

/** @param {vscode.ExtensionContext} context */
async function activate(context) {
  client = new LanguageClient(
    "usagi",
    "usagi",
    serverExecutable(),
    {
      documentSelector: [{ language: "unrealscript" }],
      synchronize: {
        // The server reloads its configuration when one of these changes.
        fileEvents: vscode.workspace.createFileSystemWatcher(
          "**/{usagi.toml,.usagi.toml}"
        ),
      },
    }
  );
  context.subscriptions.push(
    vscode.commands.registerCommand("usagi.restartServer", async () => {
      await client?.restart();
    })
  );
  await client.start();
}

async function deactivate() {
  await client?.stop();
}

module.exports = { activate, deactivate };
