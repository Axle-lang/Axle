// Status-bar indicator for the language-server lifecycle.
//
// One item, anchored bottom-left. Reflects `client.state` and gives
// the user a one-click handle to the output log. When the server is
// down or crashed, clicking the item triggers `axle.restartServer`.

import * as vscode from "vscode";
import { LanguageClient, State } from "vscode-languageclient/node";

const COMMAND_SHOW_LOG = "axle.showServerLog";
const COMMAND_RESTART = "axle.restartServer";

export function createStatusBar(
    context: vscode.ExtensionContext,
    client: LanguageClient,
): vscode.StatusBarItem {
    const item = vscode.window.createStatusBarItem(
        vscode.StatusBarAlignment.Left,
        100,
    );
    item.name = "Axle Language Server";
    context.subscriptions.push(item);

    // Render initial state (starting), then react to transitions.
    render(item, client, State.Starting);
    item.show();

    const sub = client.onDidChangeState((event) => {
        render(item, client, event.newState);
    });
    context.subscriptions.push(sub);

    return item;
}

function render(
    item: vscode.StatusBarItem,
    client: LanguageClient,
    state: State,
): void {
    const version =
        client.initializeResult?.serverInfo?.version ?? "unknown version";
    switch (state) {
        case State.Starting:
            item.text = "$(loading~spin) Axle";
            item.tooltip = "axle-lsp starting…\nClick to open the log.";
            item.command = COMMAND_SHOW_LOG;
            item.backgroundColor = undefined;
            break;
        case State.Running:
            item.text = "$(check) Axle";
            item.tooltip = `axle-lsp ${version} ready.\nClick to open the log.`;
            item.command = COMMAND_SHOW_LOG;
            item.backgroundColor = undefined;
            break;
        case State.Stopped:
            item.text = "$(error) Axle";
            item.tooltip =
                "axle-lsp is stopped. Click to restart.\n(Use 'Axle: Show Language Server Log' for details.)";
            item.command = COMMAND_RESTART;
            // Warn background so the user notices.
            item.backgroundColor = new vscode.ThemeColor(
                "statusBarItem.warningBackground",
            );
            break;
        default:
            item.text = "$(question) Axle";
            item.tooltip = "axle-lsp state unknown.\nClick to open the log.";
            item.command = COMMAND_SHOW_LOG;
            item.backgroundColor = undefined;
    }
}
