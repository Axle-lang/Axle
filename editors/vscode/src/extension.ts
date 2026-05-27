// VS Code extension for the Axle language.
//
// Spawns the `axle-lsp` binary as a stdio child process and wires it
// to VS Code via vscode-languageclient. Beyond the bare LSP client,
// the extension:
//   - registers `axle build` / `axle run` / `axle test` / `axle fmt`
//     as task providers (see src/tasks.ts);
//   - shows a status-bar item reflecting the server state with a
//     click handle to the log (see src/statusBar.ts);
//   - filters inlay hints and snippet completions client-side based
//     on `axle.inlayHints.*` / `axle.completion.snippets` settings
//     via LSP middleware (no server change required to toggle).
//
// The binary is resolved from `axle.server.path` (default:
// `axle-lsp` on PATH).

import * as path from "path";
import * as vscode from "vscode";
import {
    LanguageClient,
    LanguageClientOptions,
    ServerOptions,
    Trace,
    TransportKind,
} from "vscode-languageclient/node";

import { registerTasks } from "./tasks";
import { createStatusBar } from "./statusBar";

let client: LanguageClient | undefined;
let outputChannel: vscode.OutputChannel | undefined;
let statusBarItem: vscode.StatusBarItem | undefined;

export async function activate(context: vscode.ExtensionContext): Promise<void> {
    outputChannel = vscode.window.createOutputChannel("Axle Language Server");
    context.subscriptions.push(outputChannel);

    context.subscriptions.push(
        vscode.commands.registerCommand("axle.restartServer", async () => {
            outputChannel?.appendLine("[axle] restart requested");
            await stopClient();
            await startClient(context);
        }),
    );

    context.subscriptions.push(
        vscode.commands.registerCommand("axle.showServerLog", () => {
            outputChannel?.show(true);
        }),
    );

    context.subscriptions.push(
        vscode.workspace.onDidChangeConfiguration(async (event) => {
            // Settings that require a full server restart.
            if (
                event.affectsConfiguration("axle.server.path") ||
                event.affectsConfiguration("axle.server.extraArgs") ||
                event.affectsConfiguration("axle.server.env") ||
                event.affectsConfiguration("axle.trace.server")
            ) {
                outputChannel?.appendLine("[axle] config changed → restarting server");
                await stopClient();
                await startClient(context);
            }
            // Inlay-hints / completion filters are read at request
            // time by the middleware — no restart needed.
        }),
    );

    if (getConfig().get<boolean>("tasks.enable", true)) {
        registerTasks(context);
    }

    await startClient(context);
}

export async function deactivate(): Promise<void> {
    await stopClient();
}

async function startClient(context: vscode.ExtensionContext): Promise<void> {
    const config = getConfig();
    const configuredPath = config.get<string>("server.path", "axle-lsp").trim();
    const extraArgs = config.get<string[]>("server.extraArgs", []);
    const extraEnv = config.get<Record<string, string>>("server.env", {});
    const traceLevel = config.get<string>("trace.server", "off");

    const resolved = resolveServerPath(configuredPath);
    outputChannel?.appendLine(`[axle] server binary: ${resolved.display}`);

    const serverOptions: ServerOptions = {
        run: {
            command: resolved.command,
            args: extraArgs,
            transport: TransportKind.stdio,
            options: { env: mergeEnv(extraEnv) },
        },
        debug: {
            command: resolved.command,
            args: extraArgs,
            transport: TransportKind.stdio,
            options: { env: mergeEnv(extraEnv) },
        },
    };

    const clientOptions: LanguageClientOptions = {
        documentSelector: [{ scheme: "file", language: "axle" }],
        synchronize: {
            fileEvents: vscode.workspace.createFileSystemWatcher("**/*.axle"),
        },
        outputChannel,
        traceOutputChannel: outputChannel,
        middleware: {
            provideInlayHints: async (document, range, token, next) => {
                const cfg = getConfig();
                if (!cfg.get<boolean>("inlayHints.enable", true)) {
                    return [];
                }
                const result = await next(document, range, token);
                if (!result) {
                    return result;
                }
                const showTypes = cfg.get<boolean>(
                    "inlayHints.typeAnnotations",
                    true,
                );
                const showParams = cfg.get<boolean>(
                    "inlayHints.parameterNames",
                    true,
                );
                if (showTypes && showParams) {
                    return result;
                }
                return result.filter((h) => {
                    switch (h.kind) {
                        case vscode.InlayHintKind.Type:
                            return showTypes;
                        case vscode.InlayHintKind.Parameter:
                            return showParams;
                        default:
                            return true;
                    }
                });
            },
            provideCompletionItem: async (
                document,
                position,
                context,
                token,
                next,
            ) => {
                const result = await next(document, position, context, token);
                if (!result) {
                    return result;
                }
                if (getConfig().get<boolean>("completion.snippets", true)) {
                    return result;
                }
                // Strip snippet items when the user opted out.
                const isList = !Array.isArray(result);
                const items: vscode.CompletionItem[] = isList
                    ? (result as vscode.CompletionList).items
                    : (result as vscode.CompletionItem[]);
                const filtered = items.filter(
                    (i) => i.kind !== vscode.CompletionItemKind.Snippet,
                );
                if (!isList) {
                    return filtered;
                }
                const list = result as vscode.CompletionList;
                return new vscode.CompletionList(filtered, list.isIncomplete);
            },
        },
    };

    client = new LanguageClient(
        "axle",
        "Axle Language Server",
        serverOptions,
        clientOptions,
    );

    if (traceLevel === "verbose") {
        client.setTrace(Trace.Verbose);
    } else if (traceLevel === "messages") {
        client.setTrace(Trace.Messages);
    } else {
        client.setTrace(Trace.Off);
    }

    // Status bar is wired BEFORE start so the spinner shows during
    // the initial handshake.
    if (config.get<boolean>("statusBar.enable", true)) {
        statusBarItem?.dispose();
        statusBarItem = createStatusBar(context, client);
    }

    try {
        await client.start();
        outputChannel?.appendLine("[axle] server started");
    } catch (err) {
        outputChannel?.appendLine(`[axle] failed to start server: ${err}`);
        await reportStartupFailure(resolved.display, err);
        client = undefined;
    }
}

async function stopClient(): Promise<void> {
    if (!client) {
        return;
    }
    try {
        await client.stop();
    } catch (err) {
        outputChannel?.appendLine(`[axle] error stopping server: ${err}`);
    }
    client = undefined;
    // Drop the status-bar item bound to the previous client; the
    // next startClient() will recreate one wired to the new client.
    statusBarItem?.dispose();
    statusBarItem = undefined;
}

function getConfig(): vscode.WorkspaceConfiguration {
    return vscode.workspace.getConfiguration("axle");
}

interface ResolvedServer {
    command: string;
    display: string;
}

// Treats `${workspaceFolder}` / `~` / relative paths as expected. A
// path with no separator is left untouched so the OS resolves it
// through PATH (matches the apt/Docker install of Axle: the package
// drops `axle-lsp` next to `axle` on PATH).
function resolveServerPath(raw: string): ResolvedServer {
    if (!raw) {
        return { command: "axle-lsp", display: "axle-lsp (PATH)" };
    }

    let expanded = raw;
    if (expanded.startsWith("~")) {
        const home = process.env.HOME || process.env.USERPROFILE || "";
        expanded = path.join(home, expanded.slice(1));
    }

    const workspaceFolders = vscode.workspace.workspaceFolders ?? [];
    if (workspaceFolders.length > 0) {
        expanded = expanded.replace(
            /\$\{workspaceFolder\}/g,
            workspaceFolders[0].uri.fsPath,
        );
    }

    if (path.isAbsolute(expanded) || expanded.includes("/") || expanded.includes("\\")) {
        return { command: expanded, display: expanded };
    }

    return { command: expanded, display: `${expanded} (PATH)` };
}

function mergeEnv(extra: Record<string, string>): NodeJS.ProcessEnv {
    return { ...process.env, ...extra };
}

async function reportStartupFailure(serverPath: string, err: unknown): Promise<void> {
    const detail = err instanceof Error ? err.message : String(err);
    const installAction = "Install instructions";
    const openLogAction = "Show log";

    const selection = await vscode.window.showErrorMessage(
        `Axle: could not start the language server (${serverPath}). ${detail}`,
        installAction,
        openLogAction,
    );

    if (selection === installAction) {
        await vscode.env.openExternal(
            vscode.Uri.parse("https://axle-lang.dev/install.html"),
        );
    } else if (selection === openLogAction) {
        outputChannel?.show(true);
    }
}
