// Status-bar indicator for the language-server lifecycle.
//
// One item, anchored bottom-left. Reflects `client.state` and gives
// the user a one-click handle to the output log. When the server is
// down or crashed, clicking the item triggers `axle.restartServer`.

import * as vscode from "vscode";
import { LanguageClient, State } from "vscode-languageclient/node";

const COMMAND_SHOW_LOG = "axle.showServerLog";
const COMMAND_RESTART = "axle.restartServer";

/// A status-bar item bundled with the lifetime of its state
/// subscription. Disposing this disposes both — the caller can
/// recreate one fresh on each `client.start()` without leaking the
/// previous subscription into `context.subscriptions`.
export interface StatusBarHandle extends vscode.Disposable {
    readonly item: vscode.StatusBarItem;
}

export function createStatusBar(
    context: vscode.ExtensionContext,
    client: LanguageClient,
    extensionVersion: string,
): StatusBarHandle {
    const item = vscode.window.createStatusBarItem(
        vscode.StatusBarAlignment.Left,
        100,
    );
    item.name = "Axle Language Server";

    // Render initial state (starting), then react to transitions.
    render(item, client, State.Starting, extensionVersion);
    item.show();

    const sub = client.onDidChangeState((event) => {
        render(item, client, event.newState, extensionVersion);
    });

    const handle: StatusBarHandle = {
        item,
        dispose() {
            sub.dispose();
            item.dispose();
        },
    };
    // Register so a Code shutdown mid-restart still cleans up.
    context.subscriptions.push(handle);
    return handle;
}

/// Parse `X.Y.Z` loosely → `[major, minor]`. Returns `undefined` when
/// the string is not a recognisable semver (e.g. "unknown version"),
/// so callers stay conservative rather than warn on garbage.
function parseMajorMinor(v: string): [number, number] | undefined {
    const m = /^(\d+)\.(\d+)/.exec(v.trim());
    if (!m) {
        return undefined;
    }
    return [Number(m[1]), Number(m[2])];
}

/// True when `server` is an older `major.minor` than `extension`.
/// Conservatively false when either version cannot be parsed — a
/// missing `serverInfo.version` must not raise a false alarm.
export function isServerOlder(server: string, extension: string): boolean {
    const s = parseMajorMinor(server);
    const e = parseMajorMinor(extension);
    if (!s || !e) {
        return false;
    }
    if (s[0] !== e[0]) {
        return s[0] < e[0];
    }
    return s[1] < e[1];
}

function render(
    item: vscode.StatusBarItem,
    client: LanguageClient,
    state: State,
    extensionVersion: string,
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
            if (isServerOlder(version, extensionVersion)) {
                // A stale server is the one footgun the extension cannot
                // self-heal: surface it persistently, not just once.
                item.text = "$(warning) Axle";
                item.tooltip = `axle-lsp ${version} is older than extension ${extensionVersion} — rebuild or reinstall the server.\nClick to open the log.`;
                item.command = COMMAND_SHOW_LOG;
                item.backgroundColor = new vscode.ThemeColor(
                    "statusBarItem.warningBackground",
                );
                break;
            }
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
