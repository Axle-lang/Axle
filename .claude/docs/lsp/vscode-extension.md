# LSP — VS Code extension

**What it is.** The reference editor client in `editors/vscode/`. **Why it matters.** It adds the grammar, settings, tasks and status bar that the language protocol does not carry. **How to use it.** Read the contribution map, then the section for the setting or task you need.

The extension is a thin **LanguageClient** wrapper. It starts `axle-lsp` over stdio, forwards the editor's requests, and adds what the protocol cannot express: the grammar, the colour scopes, the task definitions, a status bar, and the client-side filters for settings.

## Architecture

```text
VS Code
  │
  ├─ contributes.*  (package.json)          static: language, grammar, scopes,
  │                                          settings schema, commands, tasks, walkthrough
  │
  └─ src/extension.ts  (activate)
        │
        ├─ LanguageClient ── stdio ──► axle-lsp   (textDocument/*, workspace/*)
        │      │
        │      └─ middleware                       client-side filters:
        │           provideInlayHints              inlayHints.enable, InlayHintKind
        │           provideCompletionItem          completion.snippets
        │           provideCodeLenses              codeLens.enable
        │
        ├─ tasks.ts        AxleTaskProvider  ── runs ──► axle <subcommand> ${file}
        ├─ statusBar.ts    Starting / Running / Stopped
        └─ onDidChangeConfiguration
               restart keys ──► stopClient + startClient
```

## Contribution map

| Manifest key | What it adds |
|---|---|
| `contributes.languages` | Registers the `.axle` extension under the language id `axle`, with `language-configuration.json` (brackets, comments, indentation, on-enter rules for doc comments). |
| `contributes.grammars` | The TextMate grammar, `syntaxes/axle.tmLanguage.json`. It colours the file before semantic tokens arrive, and it is the only syntax layer when no language client is running. |
| *(snippets, served by the server)* | Snippets come from `textDocument/completion`, in bare-identifier position only (`axle_lsp::completion::snippets`). They never appear after `.`, `::` or `:`. The extension ships no `contributes.snippets` file. |
| `contributes.semanticTokenScopes` | Maps the 15 semantic-token types onto TextMate scopes, so any theme colours Axle without per-theme rules. |
| `contributes.configurationDefaults` | The `[axle]` editor defaults (parameter hints, inlay hints, snippets sorted last), and the default `editor.semanticTokenColorCustomizations` rules for the `:axle` token scopes, for Dark+ and Light+. |
| `contributes.taskDefinitions` | Declares the `axle` task type, with `command` (required), `args` and `file`. |
| `contributes.configuration` | 12 settings, listed below. |
| `contributes.commands` | `axle.restartServer`, `axle.showServerLog`, `axle.rename`, `axle.findReferences`, `axle.formatDocument`, `axle.toggleCodeLens`. |
| `contributes.walkthroughs` | A get-started walkthrough with four steps. |

## Settings

The `extension.ts` file decides when each setting takes effect, and the table groups them by that timing.

**Restart-required.** A change restarts the server (`stopClient` then `startClient`):

| Key | Default | Effect |
|---|---|---|
| `axle.server.path` | `axle-lsp` | Path to the binary. `~` and `${workspaceFolder}` are expanded. At the default, a workspace build (`target/release/axle-lsp`, then `target/debug/axle-lsp`) is used when present, otherwise a bare name goes through `PATH`. An explicit path always overrides that discovery. |
| `axle.server.extraArgs` | `[]` | Extra arguments passed when the server starts. |
| `axle.server.env` | `{}` | Extra environment variables, for example `{ "RUST_LOG": "axle_lsp=debug" }`. |
| `axle.trace.server` | `off` | LSP trace level: `off`, `messages` or `verbose`. |

**Read per request.** A middleware reads these at each request, so a change applies at once:

| Key | Default | Effect |
|---|---|---|
| `axle.inlayHints.enable` | `true` | Master switch for inlay hints. When off, the middleware returns no hints. |
| `axle.inlayHints.typeAnnotations` | `true` | Keeps or drops `Type` hints on `let` bindings. |
| `axle.inlayHints.parameterNames` | `true` | Keeps or drops `Parameter` hints at call sites. |
| `axle.completion.snippets` | `true` | When off, the middleware strips items of kind `Snippet`. |
| `axle.codeLens.enable` | `true` | Shows or hides the reference-count lenses. The `Axle: Toggle Code Lens` command flips it. |

**Read at extension startup.** These are checked once in `activate`:

| Key | Default | Effect |
|---|---|---|
| `axle.tasks.enable` | `true` | Registers the task provider. |
| `axle.statusBar.enable` | `true` | Shows the status-bar item. |

`axle.semanticHighlighting.enable` is declared in `package.json` and described in
the extension README, but no file under `src/` reads it, so it has no effect
today (see the Limits table).

## Task providers

`src/tasks.ts` registers an `AxleTaskProvider` for the `axle` task type. It provides five default tasks, each running on the active file:

| Label | Command | Group |
|---|---|---|
| `axle: build` | `axle build ${file}` | Build |
| `axle: run` | `axle run ${file}` | Test |
| `axle: check` | `axle check ${file}` | none |
| `axle: bench` | `axle bench ${file}` | none |
| `axle: profile` | `axle profile ${file}` | none |

The `axle` binary is resolved as the **sibling** of `axle.server.path` when that path has a directory part. The packaged `axle` and `axle-lsp` ship together, so the sibling is the right binary. A bare `axle.server.path` falls back to `axle` on `PATH`.

Tasks declared by the user in `tasks.json` are accepted by `resolveTask`. The `args` and `file` fields are appended after the subcommand:

```jsonc
{
  "type": "axle",
  "command": "build",
  "args": ["--release"],
  "file": "${workspaceFolder}/src/main.axle",
  "label": "axle: release build"
}
```

The task list is hand-written. A new subcommand in the CLI's `Commands` enum (`crates/6-tools/axle_cli`) must be mirrored in `src/tasks.ts`.

## Status bar

`src/statusBar.ts` registers one item at the bottom left:

| State | Text | Click | Background |
|---|---|---|---|
| `Starting` | `$(loading~spin) Axle` | Open the log | none |
| `Running` | `$(check) Axle`, tooltip with the version | Open the log | none |
| `Running`, server older than the extension | `$(warning) Axle`, tooltip explaining the mismatch | Open the log | `statusBarItem.warningBackground` |
| `Stopped` | `$(error) Axle`, tooltip with a restart hint | Restart | `statusBarItem.warningBackground` |

The older-server case compares `major.minor` of the server with the extension version. The item's lifecycle subscription is disposed on each restart, so restarts do not leak subscriptions.

## Middleware filters

`extension.ts` installs three LanguageClient middlewares:

- **`provideInlayHints`** returns `[]` when `axle.inlayHints.enable` is off. Otherwise it keeps the server's hints whose kind matches the `Type` or `Parameter` sub-flag.
- **`provideCompletionItem`** removes `CompletionItemKind.Snippet` items when `axle.completion.snippets` is off. It keeps the `CompletionItem[]` or `CompletionList` shape the server returned.
- **`provideCodeLenses`** returns `[]` when `axle.codeLens.enable` is off.

## Grammar precedence note

The TextMate `operators` patterns list multi-character operators (`==`, `=>`, `->`, `<=`, `>=`, `<<`, `>>`) before their single-character prefixes (`=`, `<`, `>`, `&`, `|`). TextMate matches top-down, so a lone `=` rule placed first would colour `==` as two assignment tokens.

## Status

The extension is implemented and packages as a `.vsix` with `npm run package` (`vsce package`). It ships the four-step get-started walkthrough, with its Markdown in `media/`.

Not done:

- **Marketplace icon.** No `icon` key in `package.json`, and no `icon.png` is bundled.
- **Smoke test harness.** `@vscode/test-electron` is not in `package.json`. Smoke validation is manual, in an Extension Development Host (F5).
- **Debugger.** No debug adapter exists.

## See also

- [`README.md`](README.md): LSP architecture.
- [`semantic-tokens.md`](semantic-tokens.md): the token legend that `contributes.semanticTokenScopes` maps.
- [`capabilities.md`](capabilities.md): which LSP methods the server answers.
- `editors/vscode/README.md`: user-facing setup and customisation.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Semantic highlighting toggle | `axle.semanticHighlighting.enable` is declared but not read in `src/`. | `src/extension.ts`, in the configuration listener or a middleware. |
| Task list | Hand-maintained in `src/tasks.ts`, not generated from the CLI. | Generation from the CLI's `Commands` enum. |
| Marketplace icon, smoke test, debugger | Not done (see Status). | `package.json` `icon`; a `@vscode/test-electron` script; a debug adapter. |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| `editors/vscode/README.md` settings table: `axle.semanticHighlighting.enable` "Disable to fall back to the TextMate grammar only." | No file under `editors/vscode/src/` reads the setting, so disabling it changes nothing. This page's Limits row is the accurate one. | contradiction | `editors/vscode/README.md` (settings table), `editors/vscode/src/extension.ts` (no read of the key) |

