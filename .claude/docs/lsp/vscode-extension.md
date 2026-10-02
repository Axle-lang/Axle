# LSP — VS Code extension

The reference client lives at `editors/vscode/`. It's a thin
LanguageClient wrapper plus the contribution points that turn the
LSP's wire surface into a useful editor experience.

## Contribution map

| Manifest key | What it adds |
|---|---|
| `contributes.languages` | Registers `.axle` file extension under language id `axle`, points at `language-configuration.json` (brackets, comments, indentation, on-enter rules for doc-comments). |
| `contributes.grammars` | TextMate grammar (`syntaxes/axle.tmLanguage.json`). Used as a fallback before semantic tokens arrive and as a syntax layer when the LSP is unavailable. |
| (LSP-served snippets) | Snippets are delivered by the server through `textDocument/completion` in bare-identifier position only (`axle_lsp::completion::snippets`), so they never pollute member / scoped / type positions — covering `fn main`, `class`, `trait`, `try / catch`, `defer`, `spawn` / `await`, generic class / fn, struct literal, multi-arm match, doc-comment template, etc. Snippets are LSP-served only — the extension ships no native `contributes.snippets` / `snippets/axle.json`. |
| `contributes.semanticTokenScopes` | Maps each of the 15 LSP semantic-token types onto its canonical TextMate scope (`entity.name.type.class`, `entity.name.function.member`, …) so existing themes colour Axle correctly without per-theme overrides. |
| `contributes.configurationDefaults` | Ships `editor.semanticTokenColorCustomizations` defaults for the built-in Dark+ and Light+ themes, distinguishing classes / traits / enums / enum members / namespaces from the generic type colour. |
| `contributes.taskDefinitions` | Declares the `axle` task type with `command` / `args` / `file` properties. |
| `contributes.configuration` | 12 settings (see below). |
| `contributes.commands` | `axle.restartServer`, `axle.showServerLog`, `axle.rename`, `axle.findReferences`, `axle.formatDocument`, `axle.toggleCodeLens`. |

## Settings

Restart-required:

| Key | Default | Effect |
|---|---|---|
| `axle.server.path` | `axle-lsp` | Path to the binary. `~` and `${workspaceFolder}` expanded. Bare names go through `PATH`. |
| `axle.server.extraArgs` | `[]` | Extra CLI args. |
| `axle.server.env` | `{}` | Extra env vars (e.g. `{ "RUST_LOG": "axle_lsp=debug" }`). |
| `axle.trace.server` | `off` | LSP-trace level (`off` / `messages` / `verbose`). |

Live (applied without restart, via middleware filters):

| Key | Default | Effect |
|---|---|---|
| `axle.inlayHints.enable` | `true` | Master switch for inlay hints. |
| `axle.inlayHints.typeAnnotations` | `true` | Type-inference hints on `let`. |
| `axle.inlayHints.parameterNames` | `true` | Parameter-name hints at call sites. |
| `axle.semanticHighlighting.enable` | `true` | Use the server's semantic tokens. Disable for grammar-only highlighting. |
| `axle.completion.snippets` | `true` | Include snippet items in completion proposals. |
| `axle.codeLens.enable` | `true` | Show the server's code lenses (reference counts above declarations). Toggle at runtime with the `Axle: Toggle Code Lens` command. |

Activation-time (applied only at extension startup):

| Key | Default | Effect |
|---|---|---|
| `axle.tasks.enable` | `true` | Register the `axle build` / `axle run` / `axle check` / `axle bench` task providers. |
| `axle.statusBar.enable` | `true` | Show the Axle status-bar item. |

## Task providers

`src/tasks.ts` registers an `AxleTaskProvider` exposing four
default tasks under the `axle` type:

| Label | Subcommand | Group |
|---|---|---|
| `axle: build` | `axle build ${file}` | Build |
| `axle: run` | `axle run ${file}` | Test |
| `axle: check` | `axle check ${file}` | — |
| `axle: bench` | `axle bench ${file}` | — |

The `axle` binary is resolved as the sibling of
`axle.server.path` when the configured path has a directory
component, or via bare `PATH` lookup otherwise. The apt / Docker
packaging ships `axle` and `axle-lsp` together, so the sibling
heuristic finds the right binary; users with a source build point
at `${workspaceFolder}/target/release/axle-lsp` and the sibling
becomes `${workspaceFolder}/target/release/axle`.

User-declared tasks in `tasks.json` are accepted via `resolveTask`:

```jsonc
{
  "type": "axle",
  "command": "build",
  "args": ["--release"],
  "file": "${workspaceFolder}/src/main.axle",
  "label": "axle: release build"
}
```

If a new subcommand lands in `crates/6-tools/axle_cli` (Commands enum),
mirror it in `src/tasks.ts` — the source of truth is the CLI.

## Status bar

`src/statusBar.ts` registers one item, bottom-left:

| State | Text | Click | Background |
|---|---|---|---|
| `Starting` | `$(loading~spin) Axle` | Open log | — |
| `Running` | `$(check) Axle` (tooltip: version) | Open log | — |
| `Stopped` | `$(error) Axle` (tooltip: restart hint) | Restart | `statusBarItem.warningBackground` |

The handle wraps both the `StatusBarItem` and its
`onDidChangeState` subscription so the per-restart lifecycle
disposes both — no subscription leaks accumulate across server
restarts.

## Middleware filters

`src/extension.ts` installs two LanguageClient middlewares so the
live settings above take effect without restarting the server :

- **`provideInlayHints`** — short-circuits to `[]` when
  `axle.inlayHints.enable` is false; otherwise filters the server
  response by `InlayHintKind` (`Type` / `Parameter`) according to
  the sub-flags. Settings are read at request time, so toggles are
  immediate.
- **`provideCompletionItem`** — strips items with
  `CompletionItemKind.Snippet` when `axle.completion.snippets` is
  false. Preserves the `CompletionItem[]` vs `CompletionList` shape
  the server returned.

## Grammar precedence note

The TextMate `operators` patterns are ordered so multi-character
operators (`==`, `=>`, `->`, `<=`, `>=`, `<<`, `>>`) win over
their single-character prefixes (`=`, `<`, `>`, `&`, `|`). TextMate
matches top-down — a lone `=` rule listed before `==` would render
`==` as two assignment tokens.

## Status

Implemented and packageable as a `.vsix` via `npm run package`. Ships a
**Get-started walkthrough** (`contributes.walkthroughs`, four steps with
markdown in `media/`). Pending :

- **Marketplace icon** (`icon.png`) — not bundled; published
  without one.
- **Smoke test harness** (`@vscode/test-electron`) — not wired;
  smoke validation is manual (Extension Development Host, F5).
- **DAP / debugger** — no debug adapter today.

## See also

- [`README.md`](README.md) — LSP architecture
- [`semantic-tokens.md`](semantic-tokens.md) — token legend the
  manifest's `semanticTokenScopes` maps
- `editors/vscode/README.md` — user-facing setup + customisation
  guide
