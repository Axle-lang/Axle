// Task provider for `axle` subcommands.
//
// Exposes `axle build`, `axle run`, `axle test`, and `axle fmt` as
// VS Code tasks so users can hit Ctrl+Shift+B / "Tasks: Run Task"
// without configuring `tasks.json` by hand. Definitions declared in
// `tasks.json` (type "axle") are matched up by `resolveTask` so the
// user can override args / file per project.
//
// The `axle` binary is resolved from `axle.server.path`'s directory
// (axle-lsp ships next to axle in the official packaging) or falls
// back to bare `axle` on PATH.

import * as path from "path";
import * as vscode from "vscode";

interface AxleTaskDefinition extends vscode.TaskDefinition {
    type: "axle";
    command: string;
    args?: string[];
    file?: string;
}

const SOURCE = "axle";

export function registerTasks(context: vscode.ExtensionContext): void {
    const provider = new AxleTaskProvider();
    context.subscriptions.push(
        vscode.tasks.registerTaskProvider("axle", provider),
    );
}

class AxleTaskProvider implements vscode.TaskProvider {
    public provideTasks(_token: vscode.CancellationToken): vscode.Task[] {
        const axle = resolveAxleBinary();
        return [
            makeTask(axle, "build", ["build", "${file}"], vscode.TaskGroup.Build),
            makeTask(axle, "run", ["run", "${file}"], vscode.TaskGroup.Test),
            makeTask(axle, "test", ["test"], vscode.TaskGroup.Test),
            makeTask(axle, "fmt", ["fmt", "${file}"], undefined),
        ];
    }

    public resolveTask(
        task: vscode.Task,
        _token: vscode.CancellationToken,
    ): vscode.Task | undefined {
        const def = task.definition as AxleTaskDefinition;
        if (def.type !== "axle" || !def.command) {
            return undefined;
        }
        const axle = resolveAxleBinary();
        const args = def.args ?? [];
        const trailing = def.file ? [def.file] : [];
        const full = [def.command, ...args, ...trailing];
        return new vscode.Task(
            def,
            task.scope ?? vscode.TaskScope.Workspace,
            task.name || `axle: ${def.command}`,
            SOURCE,
            new vscode.ShellExecution(axle, full),
            ["$rustc"],
        );
    }
}

function makeTask(
    axle: string,
    label: string,
    args: string[],
    group: vscode.TaskGroup | undefined,
): vscode.Task {
    const def: AxleTaskDefinition = {
        type: "axle",
        command: args[0],
        args: args.slice(1),
    };
    const task = new vscode.Task(
        def,
        vscode.TaskScope.Workspace,
        `axle: ${label}`,
        SOURCE,
        new vscode.ShellExecution(axle, args),
        // Reuse the Rust problem matcher — axle diagnostics share the
        // file:line:col format. If a dedicated $axle matcher lands
        // later this is the single line to swap.
        ["$rustc"],
    );
    if (group) {
        task.group = group;
    }
    task.presentationOptions = {
        clear: true,
        focus: false,
        reveal: vscode.TaskRevealKind.Always,
        panel: vscode.TaskPanelKind.Shared,
    };
    return task;
}

// Resolves the `axle` CLI binary. Prefers the sibling of the
// configured `axle.server.path` (`axle-lsp` and `axle` ship together
// in the official packaging), falls back to a bare `axle` lookup on
// PATH.
function resolveAxleBinary(): string {
    const cfg = vscode.workspace.getConfiguration("axle");
    const raw = (cfg.get<string>("server.path", "axle-lsp") || "").trim();
    if (!raw) {
        return "axle";
    }
    if (raw === "axle-lsp" || raw === "axle") {
        // Bare name — PATH lookup, sibling resolution doesn't help.
        return "axle";
    }
    // Replace the binary basename with `axle` when the user pointed
    // at a sibling (e.g. /usr/bin/axle-lsp → /usr/bin/axle, or
    // ${workspaceFolder}/target/release/axle-lsp → …/axle).
    const dir = path.dirname(raw);
    return path.join(dir, "axle");
}
