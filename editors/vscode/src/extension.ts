// VS Code extension for the Axle language.
//
// Spawns the `axle-lsp` binary as a stdio child process and wires it
// to VS Code via vscode-languageclient. Beyond the bare LSP client,
// the extension:
//   - registers `axle build` / `axle run` / `axle check` / `axle
//     bench` as task providers (see src/tasks.ts);
//   - shows a status-bar item reflecting the server state with a
//     click handle to the log (see src/statusBar.ts);
//   - filters inlay hints and snippet completions client-side based
//     on `axle.inlayHints.*` / `axle.completion.snippets` settings
//     via LSP middleware (no server change required to toggle).
//
// The binary is resolved from `axle.server.path`. When that is left at
// its default (`axle-lsp`) the extension first auto-discovers a freshly
// built server under the workspace's `target/{release,debug}/` before
// falling back to a PATH lookup — a stale system install never shadows
// the build under development.

import * as cp from "child_process";
import * as fs from "fs";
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
import { createStatusBar, isServerOlder, StatusBarHandle } from "./statusBar";

let client: LanguageClient | undefined;
let fileWatcher: vscode.FileSystemWatcher | undefined;
let outputChannel: vscode.OutputChannel | undefined;
let statusBar: StatusBarHandle | undefined;

// Start, stop and restart run one at a time. Two of them overlapping (a failed
// start, then the configuration change it triggers, then a manual restart)
// leave a client the variable above no longer names: it stays alive and every
// provider (hover, inlay hints, code lens) answers twice.
let lifecycle: Promise<void> = Promise.resolve();
let pendingRestart: Promise<void> | undefined;

function enqueueLifecycle(operation: () => Promise<void>): Promise<void> {
    const run = lifecycle.then(operation);
    lifecycle = run.catch(() => undefined);
    return run;
}

// A restart asked for while another is still waiting is that same restart.
function restartClient(context: vscode.ExtensionContext): Promise<void> {
    if (pendingRestart) {
        return pendingRestart;
    }
    pendingRestart = enqueueLifecycle(async () => {
        pendingRestart = undefined;
        await stopClient();
        await startClient(context);
    });
    return pendingRestart;
}

export async function activate(context: vscode.ExtensionContext): Promise<void> {
    outputChannel = vscode.window.createOutputChannel("Axle Language Server");
    context.subscriptions.push(outputChannel);

    context.subscriptions.push(
        vscode.commands.registerCommand("axle.restartServer", async () => {
            outputChannel?.appendLine("[axle] restart requested");
            await restartClient(context);
        }),
    );

    context.subscriptions.push(
        vscode.commands.registerCommand("axle.showServerLog", () => {
            outputChannel?.show(true);
        }),
    );

    // Palette / context-menu entries that delegate to the built-in editor
    // actions (which drive the LSP rename / references / formatting requests).
    context.subscriptions.push(
        vscode.commands.registerCommand("axle.rename", () =>
            vscode.commands.executeCommand("editor.action.rename"),
        ),
        vscode.commands.registerCommand("axle.findReferences", () =>
            vscode.commands.executeCommand("references-view.findReferences"),
        ),
        vscode.commands.registerCommand("axle.formatDocument", () =>
            vscode.commands.executeCommand("editor.action.formatDocument"),
        ),
        vscode.commands.registerCommand("axle.toggleCodeLens", async () => {
            const cfg = getConfig();
            const enabled = cfg.get<boolean>("codeLens.enable", true);
            await cfg.update(
                "codeLens.enable",
                !enabled,
                vscode.ConfigurationTarget.Global,
            );
            outputChannel?.appendLine(
                `[axle] code lens ${!enabled ? "enabled" : "disabled"}`,
            );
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
                await restartClient(context);
            }
            // Inlay-hints / completion filters are read at request
            // time by the middleware — no restart needed.
        }),
    );

    if (getConfig().get<boolean>("tasks.enable", true)) {
        registerTasks(context);
    }

    await restartClient(context);
}

export async function deactivate(): Promise<void> {
    await enqueueLifecycle(stopClient);
}

async function startClient(context: vscode.ExtensionContext): Promise<void> {
    // Never two clients: whatever is still running goes before a new one starts.
    await stopClient();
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

    fileWatcher = vscode.workspace.createFileSystemWatcher("**/*.axle");
    const clientOptions: LanguageClientOptions = {
        documentSelector: [{ scheme: "file", language: "axle" }],
        synchronize: {
            fileEvents: fileWatcher,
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
            provideCodeLenses: async (document, token, next) => {
                // The server always computes lenses; the client suppresses
                // them when `axle.codeLens.enable` is off (toggled at runtime
                // via the `Axle: Toggle Code Lens` command).
                if (!getConfig().get<boolean>("codeLens.enable", true)) {
                    return [];
                }
                return next(document, token);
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
    const extensionVersion = extensionVersionOf(context);
    if (config.get<boolean>("statusBar.enable", true)) {
        statusBar?.dispose();
        statusBar = createStatusBar(context, client, extensionVersion);
    }

    // The two prompts below can end in a restart, which waits for this very
    // operation to finish: they run detached, never awaited from here.
    try {
        await client.start();
        outputChannel?.appendLine("[axle] server started");
        const started = client;
        void maybeWarnStaleServer(context, started, extensionVersion).catch(
            (err) => outputChannel?.appendLine(`[axle] stale-server check: ${err}`),
        );
    } catch (err) {
        outputChannel?.appendLine(`[axle] failed to start server: ${err}`);
        client = undefined;
        void reportStartupFailure(resolved.display, err).catch((reportErr) =>
            outputChannel?.appendLine(`[axle] startup report: ${reportErr}`),
        );
    }
}

// The extension's own version, the reference point for the staleness
// check. Read off the live `Extension` record so it tracks package.json.
function extensionVersionOf(context: vscode.ExtensionContext): string {
    const version = context.extension.packageJSON?.version;
    return typeof version === "string" ? version : "0.0.0";
}

async function stopClient(): Promise<void> {
    fileWatcher?.dispose();
    fileWatcher = undefined;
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
    statusBar?.dispose();
    statusBar = undefined;
}

function getConfig(): vscode.WorkspaceConfiguration {
    return vscode.workspace.getConfiguration("axle");
}

interface ResolvedServer {
    command: string;
    display: string;
}

// Resolves the server binary. An explicit configuration
// (`${workspaceFolder}` / `~` / absolute / relative / custom bare name)
// always wins. Only the default (`axle-lsp`) or an empty value triggers
// auto-discovery of a workspace build, falling back to a PATH lookup —
// so a stale system install never shadows the build under development.
function resolveServerPath(raw: string): ResolvedServer {
    if (raw && raw !== "axle-lsp") {
        return resolveConfiguredPath(raw);
    }

    const discovered = discoverWorkspaceServer();
    if (discovered) {
        return {
            command: discovered,
            display: `${discovered} (workspace build)`,
        };
    }
    return { command: "axle-lsp", display: "axle-lsp (PATH)" };
}

// Expands an explicitly-configured path. A path with no separator is
// left untouched so the OS resolves it through PATH (matches the
// apt/Docker install of Axle: the package drops `axle-lsp` next to
// `axle` on PATH).
function resolveConfiguredPath(raw: string): ResolvedServer {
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

    if (path.isAbsolute(expanded)) {
        return { command: expanded, display: expanded };
    }

    if (expanded.includes("/") || expanded.includes("\\")) {
        // A *relative* path (e.g. `./target/release/axle-lsp`) must be
        // resolved against the workspace folder — NOT the extension host's
        // cwd, which is unpredictable, so spawning the verbatim relative
        // path silently fails and the server never starts.
        if (workspaceFolders.length > 0) {
            const abs = path.resolve(workspaceFolders[0].uri.fsPath, expanded);
            return { command: abs, display: abs };
        }
        return { command: expanded, display: expanded };
    }

    return { command: expanded, display: `${expanded} (PATH)` };
}

// Looks for a workspace-local server build, preferring `release` over
// `debug`, across all workspace folders (first hit wins). Returns the
// absolute path to the binary, or `undefined` when none is present.
function discoverWorkspaceServer(): string | undefined {
    const exe = process.platform === "win32" ? "axle-lsp.exe" : "axle-lsp";
    const folders = vscode.workspace.workspaceFolders ?? [];
    for (const folder of folders) {
        const root = folder.uri.fsPath;
        for (const profile of ["release", "debug"]) {
            const candidate = path.join(root, "target", profile, exe);
            if (fs.existsSync(candidate)) {
                return candidate;
            }
        }
    }
    return undefined;
}

function mergeEnv(extra: Record<string, string>): NodeJS.ProcessEnv {
    return { ...process.env, ...extra };
}

// One-time warning when the running server is an older `major.minor`
// than the extension: such a server silently lacks the newest features,
// with no error to point at. Guarded per server version in workspace
// state so a restart with the same stale binary does not nag.
async function maybeWarnStaleServer(
    context: vscode.ExtensionContext,
    activeClient: LanguageClient,
    extensionVersion: string,
): Promise<void> {
    const serverVersion = activeClient.initializeResult?.serverInfo?.version;
    if (!serverVersion || !isServerOlder(serverVersion, extensionVersion)) {
        return;
    }

    const key = `axle.staleServerNotified.${serverVersion}`;
    if (context.workspaceState.get<boolean>(key)) {
        return;
    }
    await context.workspaceState.update(key, true);

    const rebuildAction = "Rebuild & Restart";
    const openLogAction = "Show Log";
    const selection = await vscode.window.showWarningMessage(
        `The Axle language server (v${serverVersion}) is older than the extension (v${extensionVersion}). Rebuild it to get the latest features.`,
        rebuildAction,
        openLogAction,
    );

    if (selection === rebuildAction) {
        await rebuildAndRestart();
    } else if (selection === openLogAction) {
        outputChannel?.show(true);
    }
}

// Rebuilds the server (`cargo build -p axle_lsp --release`) then drives
// the existing restart command so the new binary is picked up. Failure
// is surfaced with a handle to the log rather than thrown.
async function rebuildAndRestart(): Promise<void> {
    const ok = await runCargoBuild();
    if (ok) {
        await vscode.commands.executeCommand("axle.restartServer");
        return;
    }
    const openLogAction = "Show Log";
    const selection = await vscode.window.showErrorMessage(
        "Axle: rebuilding the language server failed. See the log for details.",
        openLogAction,
    );
    if (selection === openLogAction) {
        outputChannel?.show(true);
    }
}

// Runs the cargo build under a progress notification, streaming output
// to the channel. Resolves to true on a zero exit code.
function runCargoBuild(): Thenable<boolean> {
    return vscode.window.withProgress(
        {
            location: vscode.ProgressLocation.Notification,
            title: "Axle: rebuilding the language server…",
            cancellable: false,
        },
        () => spawnCargoBuild(),
    );
}

function spawnCargoBuild(): Promise<boolean> {
    return new Promise<boolean>((resolve) => {
        const cwd = vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
        outputChannel?.appendLine(
            "[axle] cargo build -p axle_lsp --release",
        );
        const child = cp.spawn(
            "cargo",
            ["build", "-p", "axle_lsp", "--release"],
            { cwd, shell: process.platform === "win32" },
        );
        child.stdout?.on("data", (d: Buffer) =>
            outputChannel?.append(d.toString()),
        );
        child.stderr?.on("data", (d: Buffer) =>
            outputChannel?.append(d.toString()),
        );
        child.on("error", (err) => {
            outputChannel?.appendLine(`[axle] cargo build error: ${err}`);
            resolve(false);
        });
        child.on("close", (code) => {
            outputChannel?.appendLine(
                `[axle] cargo build exited with code ${code}`,
            );
            resolve(code === 0);
        });
    });
}

async function reportStartupFailure(
    serverPath: string,
    err: unknown,
): Promise<void> {
    const detail = err instanceof Error ? err.message : String(err);
    const lower = detail.toLowerCase();
    const notFound =
        lower.includes("enoent") ||
        lower.includes("not found") ||
        lower.includes("no such file");

    const useWorkspaceAction = "Use workspace build";
    const rebuildAction = "Rebuild";
    const installAction = "Install instructions";
    const openLogAction = "Show log";

    const discovered = notFound ? discoverWorkspaceServer() : undefined;
    const actions: string[] = [];
    if (notFound) {
        if (discovered) {
            actions.push(useWorkspaceAction);
        }
        actions.push(rebuildAction);
    }
    actions.push(installAction, openLogAction);

    const message = notFound
        ? `Axle: the language-server binary was not found (${serverPath}). ${detail}`
        : `Axle: could not start the language server (${serverPath}). ${detail}`;

    const selection = await vscode.window.showErrorMessage(message, ...actions);

    if (selection === useWorkspaceAction && discovered) {
        await getConfig().update(
            "server.path",
            discovered,
            vscode.ConfigurationTarget.Workspace,
        );
        await vscode.commands.executeCommand("axle.restartServer");
    } else if (selection === rebuildAction) {
        await rebuildAndRestart();
    } else if (selection === installAction) {
        await vscode.env.openExternal(
            vscode.Uri.parse("https://axle-lang.dev/install.html"),
        );
    } else if (selection === openLogAction) {
        outputChannel?.show(true);
    }
}
